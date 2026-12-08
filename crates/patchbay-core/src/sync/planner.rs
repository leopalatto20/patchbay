use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::error::{Result, StoreError};
use crate::model::{AgentId, Scope};
use crate::sync::diff::{TargetDiff, compute_dir_diff, compute_file_diff};
use crate::sync::manifest::{ManagedEntry, ManagedEntryKind, SyncManifest};
use crate::sync::types::{
    ConflictKind, DesiredPayload, DesiredTarget, ObservedTargetState, PlanOptions, SyncConflict,
    SyncOp, SyncOpKind, SyncPlan, SyncWarning, SyncWarningKind,
};

/// Deterministically hashes a directory tree (ignoring `.DS_Store` and recording nested symlinks).
///
/// Uses the same domain separator (`patchbay-skill-tree-v1\0`) as `patchbay-adapters`.
pub fn hash_dir_tree(dir: &Path) -> Result<(String, Vec<PathBuf>)> {
    let mut files = Vec::new();
    let mut nested_symlinks = Vec::new();
    walk_tree(dir, Path::new(""), &mut files, &mut nested_symlinks)?;

    files.sort();
    nested_symlinks.sort();

    let mut hasher = blake3::Hasher::new();
    hasher.update(b"patchbay-skill-tree-v1\0");

    for rel in &files {
        let abs = dir.join(rel);
        let bytes = fs::read(&abs).map_err(|err| StoreError::io("read", &abs, err))?;
        let rel_str = rel.to_string_lossy();
        hasher.update(rel_str.as_bytes());
        hasher.update(&[0u8]);
        hasher.update(&(bytes.len() as u64).to_le_bytes());
        hasher.update(&bytes);
        hasher.update(&[0u8]);
    }

    Ok((hasher.finalize().to_hex().to_string(), nested_symlinks))
}

fn walk_tree(
    root: &Path,
    rel_prefix: &Path,
    files: &mut Vec<PathBuf>,
    nested_symlinks: &mut Vec<PathBuf>,
) -> Result<()> {
    let current = if rel_prefix.as_os_str().is_empty() {
        root.to_path_buf()
    } else {
        root.join(rel_prefix)
    };

    let mut entries = Vec::new();
    for entry in fs::read_dir(&current).map_err(|err| StoreError::io("read_dir", &current, err))? {
        let entry = entry.map_err(|err| StoreError::io("read_dir entry", &current, err))?;
        entries.push(entry);
    }
    entries.sort_by_key(|e| e.file_name());

    for entry in entries {
        let name = entry.file_name();
        if name == ".DS_Store" {
            continue;
        }
        let rel = rel_prefix.join(&name);
        let abs = entry.path();
        let meta = fs::symlink_metadata(&abs)
            .map_err(|err| StoreError::io("symlink_metadata", &abs, err))?;

        if meta.file_type().is_symlink() {
            nested_symlinks.push(rel);
        } else if meta.is_dir() {
            walk_tree(root, &rel, files, nested_symlinks)?;
        } else if meta.is_file() {
            files.push(rel);
        }
    }
    Ok(())
}

/// Inspects a single target path on disk without following top-level symlinks.
pub(crate) fn observe_target(path: &Path) -> Result<(ObservedTargetState, Vec<PathBuf>)> {
    let meta = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            return Ok((ObservedTargetState::Missing, Vec::new()));
        }
        Err(err) => return Err(StoreError::io("symlink_metadata", path, err)),
    };

    if meta.file_type().is_symlink() {
        let link_target =
            fs::read_link(path).map_err(|err| StoreError::io("read_link", path, err))?;
        return Ok((ObservedTargetState::Symlink { link_target }, Vec::new()));
    }

    if meta.is_file() {
        let bytes = fs::read(path).map_err(|err| StoreError::io("read", path, err))?;
        let content_hash = blake3::hash(&bytes).to_hex().to_string();
        return Ok((ObservedTargetState::File { content_hash }, Vec::new()));
    }

    if meta.is_dir() {
        let (content_hash, nested_symlinks) = hash_dir_tree(path)?;
        return Ok((ObservedTargetState::Dir { content_hash }, nested_symlinks));
    }

    Ok((ObservedTargetState::Other, Vec::new()))
}

/// Checks whether the observed disk state still matches the last-synced manifest entry.
pub(crate) fn matches_manifest_entry(
    observed: &ObservedTargetState,
    entry: &ManagedEntry,
) -> bool {
    match (observed, entry.entry_kind) {
        (ObservedTargetState::File { content_hash }, ManagedEntryKind::File) => {
            entry.content_hash.as_deref() == Some(content_hash.as_str())
        }
        (ObservedTargetState::Symlink { link_target }, ManagedEntryKind::Symlink) => {
            entry.symlink_target.as_deref() == Some(link_target.as_path())
        }
        (ObservedTargetState::Dir { content_hash }, ManagedEntryKind::DirCopy) => {
            entry.content_hash.as_deref() == Some(content_hash.as_str())
        }
        _ => false,
    }
}

/// Computes a deterministic [`SyncPlan`] from desired targets and the current [`SyncManifest`].
///
/// This function is strictly read-only and never modifies disk.
pub fn plan_sync(
    scope: Scope,
    desired: &[DesiredTarget],
    manifest: &SyncManifest,
    mut warnings: Vec<SyncWarning>,
    options: &PlanOptions,
) -> Result<SyncPlan> {
    let agents: BTreeSet<AgentId> = if options.agents.is_empty() {
        AgentId::ALL.into_iter().collect()
    } else {
        options.agents.clone()
    };

    // Index desired targets deterministically by target path; reject duplicates.
    let mut desired_by_path: BTreeMap<PathBuf, &DesiredTarget> = BTreeMap::new();
    for target in desired {
        if !agents.contains(&target.agent) {
            continue;
        }
        if desired_by_path
            .insert(target.target_path.clone(), target)
            .is_some()
        {
            return Err(StoreError::UnsafePath {
                path: target.target_path.clone(),
                reason: "duplicate desired target path in sync plan",
            });
        }
    }

    let mut ops = Vec::new();
    let mut conflicts = Vec::new();
    let mut unchanged_count = 0usize;

    // 1. Plan creates, updates, and strategy replacements for all desired targets.
    for target in desired_by_path.values() {
        let path = &target.target_path;
        let manifest_entry = manifest.get(path);
        let (observed, nested_symlinks) = observe_target(path)?;

        for rel in &nested_symlinks {
            warnings.push(SyncWarning {
                agent: target.agent,
                kind: SyncWarningKind::NestedSymlinkInTarget,
                path: path.join(rel),
                message: "target directory on disk contains a nested symlink".to_owned(),
            });
        }

        if !nested_symlinks.is_empty() {
            conflicts.push(SyncConflict {
                agent: target.agent,
                resource_kind: target.resource_kind,
                slug: target.slug.clone(),
                target_path: path.clone(),
                kind: ConflictKind::UnexpectedEntryKind,
                message: format!(
                    "target directory {} contains {} nested symlink(s) and cannot be safely backed up or overwritten",
                    path.display(),
                    nested_symlinks.len()
                ),
                diff: None,
            });
            continue;
        }

        match (&observed, manifest_entry) {
            // Target doesn't exist yet -> safe create.
            (ObservedTargetState::Missing, entry) => {
                let drifted = entry.is_some();
                let (kind, diff) = build_create_op(path, &target.payload);
                ops.push(SyncOp {
                    agent: target.agent,
                    resource_kind: target.resource_kind,
                    slug: target.slug.clone(),
                    target_path: path.clone(),
                    kind,
                    drifted,
                    adopts_unmanaged: false,
                    expected_before: observed,
                    diff,
                });
            }

            // Target exists on disk, NOT tracked in manifest -> unmanaged collision!
            (obs, None) => {
                if matches!(obs, ObservedTargetState::Other) {
                    conflicts.push(SyncConflict {
                        agent: target.agent,
                        resource_kind: target.resource_kind,
                        slug: target.slug.clone(),
                        target_path: path.clone(),
                        kind: ConflictKind::UnexpectedEntryKind,
                        message: format!(
                            "unmanaged special filesystem entry exists at {}",
                            path.display()
                        ),
                        diff: None,
                    });
                    continue;
                }

                let diff = build_transition_diff(path, obs, &target.payload);
                if !options.approves_unmanaged(path) {
                    conflicts.push(SyncConflict {
                        agent: target.agent,
                        resource_kind: target.resource_kind,
                        slug: target.slug.clone(),
                        target_path: path.clone(),
                        kind: ConflictKind::UnmanagedExists,
                        message: format!(
                            "unmanaged {} already exists at {}; approve adoption before syncing",
                            describe_observed_kind(obs),
                            path.display()
                        ),
                        diff: Some(diff),
                    });
                    continue;
                }

                let kind = build_update_or_replace_op(obs, &target.payload);
                ops.push(SyncOp {
                    agent: target.agent,
                    resource_kind: target.resource_kind,
                    slug: target.slug.clone(),
                    target_path: path.clone(),
                    kind,
                    drifted: false,
                    adopts_unmanaged: true,
                    expected_before: observed,
                    diff,
                });
            }

            // Target exists on disk AND is tracked in manifest.
            (obs, Some(entry)) => {
                if matches!(obs, ObservedTargetState::Other) {
                    conflicts.push(SyncConflict {
                        agent: target.agent,
                        resource_kind: target.resource_kind,
                        slug: target.slug.clone(),
                        target_path: path.clone(),
                        kind: ConflictKind::UnexpectedEntryKind,
                        message: format!(
                            "managed target {} was replaced by an unsupported filesystem entry",
                            path.display()
                        ),
                        diff: None,
                    });
                    continue;
                }

                if matches_desired_and_manifest(obs, &target.payload, entry) {
                    unchanged_count += 1;
                    continue;
                }

                // If disk already matches desired payload on a managed target (e.g. stale manifest
                // after an interrupted write), allow refreshing the manifest without blocking.
                let already_matches_desired = matches_desired_payload(obs, &target.payload);
                let drifted = !matches_manifest_entry(obs, entry);
                let diff = build_transition_diff(path, obs, &target.payload);

                if drifted && !already_matches_desired && !options.allow_drift {
                    conflicts.push(SyncConflict {
                        agent: target.agent,
                        resource_kind: target.resource_kind,
                        slug: target.slug.clone(),
                        target_path: path.clone(),
                        kind: ConflictKind::ManagedDrift,
                        message: format!(
                            "managed target {} was modified externally since last sync",
                            path.display()
                        ),
                        diff: Some(diff),
                    });
                    continue;
                }

                let kind = build_update_or_replace_op(obs, &target.payload);
                ops.push(SyncOp {
                    agent: target.agent,
                    resource_kind: target.resource_kind,
                    slug: target.slug.clone(),
                    target_path: path.clone(),
                    kind,
                    drifted,
                    adopts_unmanaged: false,
                    expected_before: observed,
                    diff,
                });
            }
        }
    }

    // 2. Plan removals for manifest-tracked targets no longer desired.
    for (path, entry) in &manifest.entries {
        if !agents.contains(&entry.agent) || desired_by_path.contains_key(path) {
            continue;
        }

        let (observed, nested_symlinks) = observe_target(path)?;
        for rel in &nested_symlinks {
            warnings.push(SyncWarning {
                agent: entry.agent,
                kind: SyncWarningKind::NestedSymlinkInTarget,
                path: path.join(rel),
                message: "managed target directory scheduled for removal contains a nested symlink"
                    .to_owned(),
            });
        }
        if !nested_symlinks.is_empty() {
            conflicts.push(SyncConflict {
                agent: entry.agent,
                resource_kind: entry.resource_kind,
                slug: entry.slug.clone(),
                target_path: path.clone(),
                kind: ConflictKind::UnexpectedEntryKind,
                message: format!(
                    "managed directory {} contains {} nested symlink(s) and cannot be safely backed up or removed",
                    path.display(),
                    nested_symlinks.len()
                ),
                diff: None,
            });
            continue;
        }

        match &observed {
            ObservedTargetState::Missing => {
                // Already deleted externally; still plan removal so manifest is cleaned up.
                let (kind, diff) = build_missing_removal_op(path, entry);
                ops.push(SyncOp {
                    agent: entry.agent,
                    resource_kind: entry.resource_kind,
                    slug: entry.slug.clone(),
                    target_path: path.clone(),
                    kind,
                    drifted: true,
                    adopts_unmanaged: false,
                    expected_before: observed,
                    diff,
                });
            }
            ObservedTargetState::Other => {
                conflicts.push(SyncConflict {
                    agent: entry.agent,
                    resource_kind: entry.resource_kind,
                    slug: entry.slug.clone(),
                    target_path: path.clone(),
                    kind: ConflictKind::UnexpectedEntryKind,
                    message: format!(
                        "managed target {} is an unsupported filesystem entry and cannot be removed safely",
                        path.display()
                    ),
                    diff: None,
                });
            }
            obs => {
                let drifted = !matches_manifest_entry(obs, entry);
                let diff = build_removal_diff(path, obs);
                if drifted && !options.allow_drift {
                    conflicts.push(SyncConflict {
                        agent: entry.agent,
                        resource_kind: entry.resource_kind,
                        slug: entry.slug.clone(),
                        target_path: path.clone(),
                        kind: ConflictKind::ManagedDrift,
                        message: format!(
                            "managed target {} scheduled for removal was modified externally since last sync",
                            path.display()
                        ),
                        diff: Some(diff),
                    });
                    continue;
                }

                let kind = build_observed_removal_op(obs);
                ops.push(SyncOp {
                    agent: entry.agent,
                    resource_kind: entry.resource_kind,
                    slug: entry.slug.clone(),
                    target_path: path.clone(),
                    kind,
                    drifted,
                    adopts_unmanaged: false,
                    expected_before: observed,
                    diff,
                });
            }
        }
    }

    // Deterministic sorting across ops, conflicts, and warnings.
    ops.sort_by(|a, b| (a.agent, &a.target_path).cmp(&(b.agent, &b.target_path)));
    conflicts.sort_by(|a, b| (a.agent, &a.target_path, a.kind).cmp(&(b.agent, &b.target_path, b.kind)));
    warnings.sort_by(|a, b| {
        (a.agent, a.kind, &a.path, &a.message).cmp(&(b.agent, b.kind, &b.path, &b.message))
    });
    warnings.dedup();

    Ok(SyncPlan {
        scope,
        agents,
        ops,
        conflicts,
        warnings,
        unchanged_count,
    })
}

fn matches_desired_payload(observed: &ObservedTargetState, desired: &DesiredPayload) -> bool {
    match (observed, desired) {
        (
            ObservedTargetState::File { content_hash: obs },
            DesiredPayload::File { content_hash, .. },
        ) => obs == content_hash,
        (
            ObservedTargetState::Symlink { link_target: obs },
            DesiredPayload::SkillSymlink { source_dir },
        ) => obs == source_dir,
        (
            ObservedTargetState::Dir { content_hash: obs },
            DesiredPayload::SkillDirCopy { content_hash, .. },
        ) => obs == content_hash,
        _ => false,
    }
}

fn matches_desired_and_manifest(
    observed: &ObservedTargetState,
    desired: &DesiredPayload,
    entry: &ManagedEntry,
) -> bool {
    match (observed, desired, entry.entry_kind) {
        (
            ObservedTargetState::File { content_hash: obs },
            DesiredPayload::File { content_hash, .. },
            ManagedEntryKind::File,
        ) => obs == content_hash && entry.content_hash.as_deref() == Some(content_hash.as_str()),
        (
            ObservedTargetState::Symlink { link_target: obs },
            DesiredPayload::SkillSymlink { source_dir },
            ManagedEntryKind::Symlink,
        ) => obs == source_dir && entry.symlink_target.as_deref() == Some(source_dir.as_path()),
        (
            ObservedTargetState::Dir { content_hash: obs },
            DesiredPayload::SkillDirCopy { content_hash, .. },
            ManagedEntryKind::DirCopy,
        ) => obs == content_hash && entry.content_hash.as_deref() == Some(content_hash.as_str()),
        _ => false,
    }
}

fn build_create_op(path: &Path, payload: &DesiredPayload) -> (SyncOpKind, TargetDiff) {
    match payload {
        DesiredPayload::File {
            bytes,
            content_hash,
        } => {
            let new_text = String::from_utf8_lossy(bytes);
            let diff = TargetDiff::File(compute_file_diff(path, None, Some(&new_text)));
            (
                SyncOpKind::CreateFile {
                    bytes: bytes.clone(),
                    content_hash: content_hash.clone(),
                },
                diff,
            )
        }
        DesiredPayload::SkillSymlink { source_dir } => (
            SyncOpKind::CreateSymlink {
                link_target: source_dir.clone(),
            },
            TargetDiff::Symlink {
                path: path.to_path_buf(),
                old_target: None,
                new_target: Some(source_dir.clone()),
            },
        ),
        DesiredPayload::SkillDirCopy {
            source_dir,
            content_hash,
        } => (
            SyncOpKind::CreateDirCopy {
                source_dir: source_dir.clone(),
                content_hash: content_hash.clone(),
            },
            compute_dir_diff(path, None, Some(source_dir)),
        ),
    }
}

fn build_update_or_replace_op(
    observed: &ObservedTargetState,
    payload: &DesiredPayload,
) -> SyncOpKind {
    match (observed, payload) {
        (
            ObservedTargetState::File { content_hash: old },
            DesiredPayload::File {
                bytes,
                content_hash: new,
            },
        ) => SyncOpKind::UpdateFile {
            bytes: bytes.clone(),
            old_hash: old.clone(),
            new_hash: new.clone(),
        },
        (
            ObservedTargetState::Symlink { link_target: old },
            DesiredPayload::SkillSymlink { source_dir: new },
        ) => SyncOpKind::UpdateSymlink {
            old_target: old.clone(),
            new_target: new.clone(),
        },
        (
            ObservedTargetState::Dir { content_hash: old },
            DesiredPayload::SkillDirCopy {
                source_dir,
                content_hash: new,
            },
        ) => SyncOpKind::UpdateDirCopy {
            source_dir: source_dir.clone(),
            old_hash: old.clone(),
            new_hash: new.clone(),
        },
        _ => SyncOpKind::ReplaceEntry {
            payload: payload.clone(),
        },
    }
}

fn build_transition_diff(
    path: &Path,
    observed: &ObservedTargetState,
    payload: &DesiredPayload,
) -> TargetDiff {
    match (observed, payload) {
        (ObservedTargetState::File { .. }, DesiredPayload::File { bytes, .. }) => {
            let old_text = fs::read(path)
                .ok()
                .map(|b| String::from_utf8_lossy(&b).into_owned());
            let new_text = String::from_utf8_lossy(bytes);
            TargetDiff::File(compute_file_diff(path, old_text.as_deref(), Some(&new_text)))
        }
        (
            ObservedTargetState::Symlink { link_target },
            DesiredPayload::SkillSymlink { source_dir },
        ) => TargetDiff::Symlink {
            path: path.to_path_buf(),
            old_target: Some(link_target.clone()),
            new_target: Some(source_dir.clone()),
        },
        (ObservedTargetState::Dir { .. }, DesiredPayload::SkillDirCopy { source_dir, .. }) => {
            compute_dir_diff(path, Some(path), Some(source_dir))
        }
        _ => TargetDiff::Summary {
            path: path.to_path_buf(),
            description: format!(
                "replace {} with {}",
                describe_observed_kind(observed),
                describe_desired_kind(payload)
            ),
        },
    }
}

fn build_removal_diff(path: &Path, observed: &ObservedTargetState) -> TargetDiff {
    match observed {
        ObservedTargetState::File { .. } => {
            let old_text = fs::read(path)
                .ok()
                .map(|b| String::from_utf8_lossy(&b).into_owned());
            TargetDiff::File(compute_file_diff(path, old_text.as_deref(), None))
        }
        ObservedTargetState::Symlink { link_target } => TargetDiff::Symlink {
            path: path.to_path_buf(),
            old_target: Some(link_target.clone()),
            new_target: None,
        },
        ObservedTargetState::Dir { .. } => compute_dir_diff(path, Some(path), None),
        ObservedTargetState::Missing | ObservedTargetState::Other => TargetDiff::Summary {
            path: path.to_path_buf(),
            description: "remove target".to_owned(),
        },
    }
}

fn build_observed_removal_op(observed: &ObservedTargetState) -> SyncOpKind {
    match observed {
        ObservedTargetState::File { content_hash } => SyncOpKind::RemoveFile {
            old_hash: content_hash.clone(),
        },
        ObservedTargetState::Symlink { link_target } => SyncOpKind::RemoveSymlink {
            old_target: link_target.clone(),
        },
        ObservedTargetState::Dir { content_hash } => SyncOpKind::RemoveDirCopy {
            old_hash: content_hash.clone(),
        },
        ObservedTargetState::Missing | ObservedTargetState::Other => {
            unreachable!("Missing and Other observed states are handled before build_observed_removal_op")
        }
    }
}

fn build_missing_removal_op(path: &Path, entry: &ManagedEntry) -> (SyncOpKind, TargetDiff) {
    let kind = match entry.entry_kind {
        ManagedEntryKind::File => SyncOpKind::RemoveFile {
            old_hash: entry.content_hash.clone().unwrap_or_default(),
        },
        ManagedEntryKind::Symlink => SyncOpKind::RemoveSymlink {
            old_target: entry.symlink_target.clone().unwrap_or_default(),
        },
        ManagedEntryKind::DirCopy => SyncOpKind::RemoveDirCopy {
            old_hash: entry.content_hash.clone().unwrap_or_default(),
        },
    };
    let diff = TargetDiff::Summary {
        path: path.to_path_buf(),
        description: "prune missing managed entry from manifest".to_owned(),
    };
    (kind, diff)
}

fn describe_observed_kind(obs: &ObservedTargetState) -> &'static str {
    match obs {
        ObservedTargetState::Missing => "missing entry",
        ObservedTargetState::File { .. } => "file",
        ObservedTargetState::Symlink { .. } => "symlink",
        ObservedTargetState::Dir { .. } => "directory",
        ObservedTargetState::Other => "special entry",
    }
}

fn describe_desired_kind(payload: &DesiredPayload) -> &'static str {
    match payload {
        DesiredPayload::File { .. } => "file",
        DesiredPayload::SkillSymlink { .. } => "symlink",
        DesiredPayload::SkillDirCopy { .. } => "copied skill directory",
    }
}
