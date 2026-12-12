use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use crate::error::{Result, StoreError};
use crate::model::{AgentId, Scope};
use crate::sync::diff::{TargetDiff, compute_dir_diff, compute_file_diff};
use crate::sync::manifest::{ManagedEntry, ManagedEntryState, SyncManifest};
use crate::sync::observe::{matches_manifest_entry, observe_target};
use crate::sync::types::{
    ConflictKind, DesiredPayload, DesiredTarget, ObservedTargetState, PlanOptions, SyncConflict,
    SyncOp, SyncOpKind, SyncOpOrigin, SyncPlan, SyncWarning, SyncWarningKind,
};

struct PlanAccumulator {
    ops: Vec<SyncOp>,
    conflicts: Vec<SyncConflict>,
    warnings: Vec<SyncWarning>,
    unchanged_count: usize,
}

/// Computes a deterministic [`SyncPlan`] from desired targets and the current [`SyncManifest`].
///
/// This function is strictly read-only and never modifies disk.
pub fn plan_sync(
    scope: Scope,
    desired: &[DesiredTarget],
    manifest: &SyncManifest,
    warnings: Vec<SyncWarning>,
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

    let mut acc = PlanAccumulator {
        ops: Vec::new(),
        conflicts: Vec::new(),
        warnings,
        unchanged_count: 0,
    };

    // 1. Plan creates, updates, and strategy replacements for all desired targets.
    for target in desired_by_path.values() {
        plan_desired_target(target, manifest.get(&target.target_path), options, &mut acc)?;
    }

    // 2. Plan removals for manifest-tracked targets no longer desired.
    for (path, entry) in &manifest.entries {
        if !agents.contains(&entry.agent) || desired_by_path.contains_key(path) {
            continue;
        }
        plan_removed_entry(path, entry, options, &mut acc)?;
    }

    // Deterministic sorting across ops, conflicts, and warnings.
    acc.ops
        .sort_by(|a, b| (a.agent, &a.target_path).cmp(&(b.agent, &b.target_path)));
    acc.conflicts.sort_by(|a, b| {
        (a.agent, &a.target_path, a.kind).cmp(&(b.agent, &b.target_path, b.kind))
    });
    acc.warnings.sort_by(|a, b| {
        (a.agent, a.kind, &a.path, &a.message).cmp(&(b.agent, b.kind, &b.path, &b.message))
    });
    acc.warnings.dedup();

    Ok(SyncPlan {
        scope,
        agents,
        ops: acc.ops,
        conflicts: acc.conflicts,
        warnings: acc.warnings,
        unchanged_count: acc.unchanged_count,
    })
}

/// Explicit per-target reconciliation state computed from
/// `(desired, manifest_entry, observed_disk, nested_symlinks, options)`.
enum DesiredReconciliation {
    BlockedNestedSymlinks { count: usize },
    CreateMissing { origin: SyncOpOrigin },
    BlockedUnmanagedSpecial,
    BlockedUnmanagedCollision,
    AdoptUnmanaged,
    BlockedManagedSpecial,
    InSync,
    BlockedManagedDrift,
    UpdateOrReplace { origin: SyncOpOrigin },
}

enum RemovalReconciliation {
    BlockedNestedSymlinks { count: usize },
    PruneMissing,
    BlockedManagedSpecial,
    BlockedManagedDrift,
    RemovePresent { origin: SyncOpOrigin },
}

fn classify_desired_target(
    target: &DesiredTarget,
    manifest_entry: Option<&ManagedEntry>,
    observed: &ObservedTargetState,
    nested_symlinks: &[PathBuf],
    options: &PlanOptions,
) -> DesiredReconciliation {
    if !nested_symlinks.is_empty() {
        return DesiredReconciliation::BlockedNestedSymlinks {
            count: nested_symlinks.len(),
        };
    }

    match (observed, manifest_entry) {
        (ObservedTargetState::Missing, entry) => DesiredReconciliation::CreateMissing {
            origin: if entry.is_some() {
                SyncOpOrigin::OverwriteDrift
            } else {
                SyncOpOrigin::Normal
            },
        },
        (ObservedTargetState::Other, None) => DesiredReconciliation::BlockedUnmanagedSpecial,
        (_, None) => {
            if options.approves_unmanaged(&target.target_path) {
                DesiredReconciliation::AdoptUnmanaged
            } else {
                DesiredReconciliation::BlockedUnmanagedCollision
            }
        }
        (ObservedTargetState::Other, Some(_)) => DesiredReconciliation::BlockedManagedSpecial,
        (obs, Some(entry)) => {
            if matches_desired_and_manifest(obs, &target.payload, entry) {
                return DesiredReconciliation::InSync;
            }
            // If disk already matches desired payload on a managed target (e.g. stale manifest
            // after an interrupted write), allow refreshing the manifest without blocking.
            let already_matches_desired = matches_desired_payload(obs, &target.payload);
            let drifted = !matches_manifest_entry(obs, entry);
            if drifted && !already_matches_desired && !options.allow_drift {
                DesiredReconciliation::BlockedManagedDrift
            } else {
                DesiredReconciliation::UpdateOrReplace {
                    origin: if drifted {
                        SyncOpOrigin::OverwriteDrift
                    } else {
                        SyncOpOrigin::Normal
                    },
                }
            }
        }
    }
}

fn classify_removed_entry(
    entry: &ManagedEntry,
    observed: &ObservedTargetState,
    nested_symlinks: &[PathBuf],
    options: &PlanOptions,
) -> RemovalReconciliation {
    if !nested_symlinks.is_empty() {
        return RemovalReconciliation::BlockedNestedSymlinks {
            count: nested_symlinks.len(),
        };
    }

    match observed {
        ObservedTargetState::Missing => RemovalReconciliation::PruneMissing,
        ObservedTargetState::Other => RemovalReconciliation::BlockedManagedSpecial,
        obs => {
            let drifted = !matches_manifest_entry(obs, entry);
            if drifted && !options.allow_drift {
                RemovalReconciliation::BlockedManagedDrift
            } else {
                RemovalReconciliation::RemovePresent {
                    origin: if drifted {
                        SyncOpOrigin::OverwriteDrift
                    } else {
                        SyncOpOrigin::Normal
                    },
                }
            }
        }
    }
}

fn plan_desired_target(
    target: &DesiredTarget,
    manifest_entry: Option<&ManagedEntry>,
    options: &PlanOptions,
    acc: &mut PlanAccumulator,
) -> Result<()> {
    let path = &target.target_path;
    let (observed, nested_symlinks) = observe_target(path)?;

    for rel in &nested_symlinks {
        acc.warnings.push(SyncWarning {
            agent: target.agent,
            kind: SyncWarningKind::NestedSymlinkInTarget,
            path: path.join(rel),
            message: "target directory on disk contains a nested symlink".to_owned(),
        });
    }

    match classify_desired_target(target, manifest_entry, &observed, &nested_symlinks, options) {
        DesiredReconciliation::BlockedNestedSymlinks { count } => {
            acc.conflicts.push(SyncConflict {
                agent: target.agent,
                resource_kind: target.resource_kind,
                slug: target.slug.clone(),
                target_path: path.clone(),
                kind: ConflictKind::UnexpectedEntryKind,
                message: format!(
                    "target directory {} contains {count} nested symlink(s) and cannot be safely backed up or overwritten",
                    path.display(),
                ),
                diff: None,
            });
        }
        DesiredReconciliation::CreateMissing { origin } => {
            let (kind, diff) = build_create_op(path, &target.payload);
            acc.ops.push(SyncOp {
                agent: target.agent,
                resource_kind: target.resource_kind,
                slug: target.slug.clone(),
                target_path: path.clone(),
                kind,
                origin,
                expected_before: observed,
                diff,
            });
        }
        DesiredReconciliation::BlockedUnmanagedSpecial => {
            acc.conflicts.push(SyncConflict {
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
        }
        DesiredReconciliation::BlockedUnmanagedCollision => {
            let diff = build_transition_diff(path, &observed, &target.payload);
            acc.conflicts.push(SyncConflict {
                agent: target.agent,
                resource_kind: target.resource_kind,
                slug: target.slug.clone(),
                target_path: path.clone(),
                kind: ConflictKind::UnmanagedExists,
                message: format!(
                    "unmanaged {} already exists at {}; approve adoption before syncing",
                    describe_observed_kind(&observed),
                    path.display()
                ),
                diff: Some(diff),
            });
        }
        DesiredReconciliation::AdoptUnmanaged => {
            let diff = build_transition_diff(path, &observed, &target.payload);
            let kind = build_update_or_replace_op(&observed, &target.payload);
            acc.ops.push(SyncOp {
                agent: target.agent,
                resource_kind: target.resource_kind,
                slug: target.slug.clone(),
                target_path: path.clone(),
                kind,
                origin: SyncOpOrigin::AdoptUnmanaged,
                expected_before: observed,
                diff,
            });
        }
        DesiredReconciliation::BlockedManagedSpecial => {
            acc.conflicts.push(SyncConflict {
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
        }
        DesiredReconciliation::InSync => {
            acc.unchanged_count += 1;
        }
        DesiredReconciliation::BlockedManagedDrift => {
            let diff = build_transition_diff(path, &observed, &target.payload);
            acc.conflicts.push(SyncConflict {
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
        }
        DesiredReconciliation::UpdateOrReplace { origin } => {
            let diff = build_transition_diff(path, &observed, &target.payload);
            let kind = build_update_or_replace_op(&observed, &target.payload);
            acc.ops.push(SyncOp {
                agent: target.agent,
                resource_kind: target.resource_kind,
                slug: target.slug.clone(),
                target_path: path.clone(),
                kind,
                origin,
                expected_before: observed,
                diff,
            });
        }
    }

    Ok(())
}

fn plan_removed_entry(
    path: &Path,
    entry: &ManagedEntry,
    options: &PlanOptions,
    acc: &mut PlanAccumulator,
) -> Result<()> {
    let (observed, nested_symlinks) = observe_target(path)?;
    for rel in &nested_symlinks {
        acc.warnings.push(SyncWarning {
            agent: entry.agent,
            kind: SyncWarningKind::NestedSymlinkInTarget,
            path: path.join(rel),
            message: "managed target directory scheduled for removal contains a nested symlink"
                .to_owned(),
        });
    }

    match classify_removed_entry(entry, &observed, &nested_symlinks, options) {
        RemovalReconciliation::BlockedNestedSymlinks { count } => {
            acc.conflicts.push(SyncConflict {
                agent: entry.agent,
                resource_kind: entry.resource_kind,
                slug: entry.slug.clone(),
                target_path: path.to_path_buf(),
                kind: ConflictKind::UnexpectedEntryKind,
                message: format!(
                    "managed directory {} contains {count} nested symlink(s) and cannot be safely backed up or removed",
                    path.display(),
                ),
                diff: None,
            });
        }
        RemovalReconciliation::PruneMissing => {
            // Already deleted externally; still plan removal so manifest is cleaned up.
            let (kind, diff) = build_missing_removal_op(path, entry);
            acc.ops.push(SyncOp {
                agent: entry.agent,
                resource_kind: entry.resource_kind,
                slug: entry.slug.clone(),
                target_path: path.to_path_buf(),
                kind,
                origin: SyncOpOrigin::OverwriteDrift,
                expected_before: observed,
                diff,
            });
        }
        RemovalReconciliation::BlockedManagedSpecial => {
            acc.conflicts.push(SyncConflict {
                agent: entry.agent,
                resource_kind: entry.resource_kind,
                slug: entry.slug.clone(),
                target_path: path.to_path_buf(),
                kind: ConflictKind::UnexpectedEntryKind,
                message: format!(
                    "managed target {} is an unsupported filesystem entry and cannot be removed safely",
                    path.display()
                ),
                diff: None,
            });
        }
        RemovalReconciliation::BlockedManagedDrift => {
            let diff = build_removal_diff(path, &observed);
            acc.conflicts.push(SyncConflict {
                agent: entry.agent,
                resource_kind: entry.resource_kind,
                slug: entry.slug.clone(),
                target_path: path.to_path_buf(),
                kind: ConflictKind::ManagedDrift,
                message: format!(
                    "managed target {} scheduled for removal was modified externally since last sync",
                    path.display()
                ),
                diff: Some(diff),
            });
        }
        RemovalReconciliation::RemovePresent { origin } => {
            let diff = build_removal_diff(path, &observed);
            let kind = build_observed_removal_op(&observed);
            acc.ops.push(SyncOp {
                agent: entry.agent,
                resource_kind: entry.resource_kind,
                slug: entry.slug.clone(),
                target_path: path.to_path_buf(),
                kind,
                origin,
                expected_before: observed,
                diff,
            });
        }
    }

    Ok(())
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
    match (observed, desired, &entry.state) {
        (
            ObservedTargetState::File { content_hash: obs },
            DesiredPayload::File { content_hash, .. },
            ManagedEntryState::File {
                content_hash: manifest_hash,
            },
        ) => obs == content_hash && manifest_hash == content_hash,
        (
            ObservedTargetState::Symlink { link_target: obs },
            DesiredPayload::SkillSymlink { source_dir },
            ManagedEntryState::Symlink { symlink_target },
        ) => obs == source_dir && symlink_target == source_dir,
        (
            ObservedTargetState::Dir { content_hash: obs },
            DesiredPayload::SkillDirCopy { content_hash, .. },
            ManagedEntryState::DirCopy {
                content_hash: manifest_hash,
            },
        ) => obs == content_hash && manifest_hash == content_hash,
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
            unreachable!(
                "Missing and Other observed states are handled before build_observed_removal_op"
            )
        }
    }
}

fn build_missing_removal_op(path: &Path, entry: &ManagedEntry) -> (SyncOpKind, TargetDiff) {
    let kind = match &entry.state {
        ManagedEntryState::File { content_hash } => SyncOpKind::RemoveFile {
            old_hash: content_hash.clone(),
        },
        ManagedEntryState::Symlink { symlink_target } => SyncOpKind::RemoveSymlink {
            old_target: symlink_target.clone(),
        },
        ManagedEntryState::DirCopy { content_hash } => SyncOpKind::RemoveDirCopy {
            old_hash: content_hash.clone(),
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
