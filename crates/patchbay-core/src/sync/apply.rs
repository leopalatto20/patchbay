use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use tempfile::NamedTempFile;

use crate::error::{Result, StoreError};
use crate::model::Scope;
use crate::paths::StoreLayout;
use crate::store::atomic::{acquire_exclusive_lock, copy_tree_safe, sync_dir};
use crate::sync::backup::{
    BackupEntryState, BackupTargetRecord, DEFAULT_MAX_SYNC_BACKUPS, capture_sync_snapshot,
    load_snapshot_for_id, prune_old_sync_snapshots,
};
use crate::sync::manifest::{
    ManagedEntry, ManagedEntryKind, SyncManifest, read_manifest_unchecked, write_manifest_locked,
};
use crate::sync::planner::observe_target;
use crate::sync::types::{
    ApplyReport, DesiredPayload, ObservedTargetState, RollbackOptions, RollbackReport, SyncOp,
    SyncOpKind, SyncPlan,
};

static TMP_LINK_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Applies a computed [`SyncPlan`] atomically with pre-sync backup and automatic rollback on error.
///
/// - Refuses to mutate disk if `plan.has_conflicts()`.
/// - Verifies that every target's on-disk pre-image still matches `op.expected_before` (TOCTOU guard).
/// - Captures a timestamped backup snapshot before applying any mutations.
/// - Rolls back already-applied operations automatically if any operation fails mid-apply.
pub fn apply_sync_plan(layout: &StoreLayout, plan: &SyncPlan) -> Result<ApplyReport> {
    apply_sync_plan_with_retention(layout, plan, DEFAULT_MAX_SYNC_BACKUPS)
}

/// Same as [`apply_sync_plan`], with a configurable backup snapshot retention count.
pub fn apply_sync_plan_with_retention(
    layout: &StoreLayout,
    plan: &SyncPlan,
    max_sync_backups: usize,
) -> Result<ApplyReport> {
    if plan.has_conflicts() {
        return Err(StoreError::SyncConflicts {
            count: plan.conflicts.len(),
        });
    }

    let scope_layout = layout.scope_layout(&plan.scope)?;
    let _lock = acquire_exclusive_lock(&layout.lock_file())?;
    let mut manifest = read_manifest_unchecked(&scope_layout)?;

    if plan.ops.is_empty() {
        return Ok(ApplyReport {
            scope: plan.scope.clone(),
            backup_snapshot_id: None,
            applied_ops: 0,
            created: 0,
            updated: 0,
            removed: 0,
            manifest_entries: manifest.len(),
        });
    }

    // 1. Validate target paths and verify TOCTOU pre-images before mutating anything on disk.
    for op in &plan.ops {
        validate_target_path(&op.target_path)?;
        let (current, _) = observe_target(&op.target_path)?;
        if current != op.expected_before {
            return Err(StoreError::SyncPreconditionFailed {
                path: op.target_path.clone(),
                reason: format!(
                    "expected {:?} before apply, found {:?}",
                    op.expected_before, current
                ),
            });
        }
    }

    // 2. Capture complete pre-sync backup snapshot (including `Missing` for new targets).
    let backup_targets: Vec<(PathBuf, Option<ObservedTargetState>)> = plan
        .ops
        .iter()
        .map(|op| (op.target_path.clone(), Some(expected_after_state(&op.kind))))
        .collect();

    let (snap_dir, snap_doc) = capture_sync_snapshot(
        layout,
        &scope_layout,
        "sync",
        plan.agents.clone(),
        &manifest,
        &backup_targets,
    )?;

    // 3. Apply each operation; roll back automatically on first error.
    let now_secs = unix_now_secs();
    let mut created = 0usize;
    let mut updated = 0usize;
    let mut removed = 0usize;

    for (idx, op) in plan.ops.iter().enumerate() {
        if let Err(err) = execute_single_op(op) {
            let rollback_res = restore_records_in_reverse(&snap_dir, &snap_doc.targets[..=idx]);
            let rollback_status = match rollback_res {
                Ok(_) => format!("restored {} target(s) from {}", idx + 1, snap_doc.snapshot_id),
                Err(rb_err) => format!("partial rollback error: {rb_err}"),
            };
            return Err(StoreError::SyncApplyFailed {
                operation: op_label(&op.kind),
                path: op.target_path.clone(),
                message: err.to_string(),
                rollback_status,
            });
        }

        match &op.kind {
            SyncOpKind::CreateFile { .. }
            | SyncOpKind::CreateSymlink { .. }
            | SyncOpKind::CreateDirCopy { .. } => created += 1,
            SyncOpKind::UpdateFile { .. }
            | SyncOpKind::UpdateSymlink { .. }
            | SyncOpKind::UpdateDirCopy { .. }
            | SyncOpKind::ReplaceEntry { .. } => updated += 1,
            SyncOpKind::RemoveFile { .. }
            | SyncOpKind::RemoveSymlink { .. }
            | SyncOpKind::RemoveDirCopy { .. } => removed += 1,
        }

        update_manifest_for_op(&mut manifest, op, now_secs);
    }

    // 4. Persist updated manifest atomically.
    if let Err(err) = write_manifest_locked(layout, &scope_layout, &manifest) {
        let rollback_res = restore_records_in_reverse(&snap_dir, &snap_doc.targets);
        let rollback_status = match rollback_res {
            Ok(_) => format!(
                "restored {} target(s) from {}",
                snap_doc.targets.len(),
                snap_doc.snapshot_id
            ),
            Err(rb_err) => format!("partial rollback error: {rb_err}"),
        };
        return Err(StoreError::SyncApplyFailed {
            operation: "write_manifest",
            path: scope_layout.manifest_file(),
            message: err.to_string(),
            rollback_status,
        });
    }

    // 5. Prune oldest snapshots only after apply + manifest write have succeeded.
    prune_old_sync_snapshots(
        &scope_layout.sync_backups_dir(),
        max_sync_backups,
        &[snap_doc.snapshot_id.as_str()],
    )?;

    Ok(ApplyReport {
        scope: plan.scope.clone(),
        backup_snapshot_id: Some(snap_doc.snapshot_id),
        applied_ops: plan.ops.len(),
        created,
        updated,
        removed,
        manifest_entries: manifest.len(),
    })
}

/// Restores all targets and `manifest.toml` entries covered by a retained sync backup snapshot.
pub fn rollback_sync(
    layout: &StoreLayout,
    scope: &Scope,
    snapshot_id: &str,
    options: &RollbackOptions,
) -> Result<RollbackReport> {
    rollback_sync_with_retention(layout, scope, snapshot_id, options, DEFAULT_MAX_SYNC_BACKUPS)
}

/// Same as [`rollback_sync`], with a configurable backup snapshot retention count.
pub fn rollback_sync_with_retention(
    layout: &StoreLayout,
    scope: &Scope,
    snapshot_id: &str,
    options: &RollbackOptions,
    max_sync_backups: usize,
) -> Result<RollbackReport> {
    let scope_layout = layout.scope_layout(scope)?;
    let _lock = acquire_exclusive_lock(&layout.lock_file())?;
    let (snap_dir, snap_doc) = load_snapshot_for_id(&scope_layout, snapshot_id)?;

    // 1. Detect post-sync external drift on any target covered by this snapshot.
    let mut drifted_targets = BTreeMap::new();
    for rec in &snap_doc.targets {
        if let Some(expected) = &rec.expected_after {
            let (current, _) = observe_target(&rec.target_path)?;
            if &current != expected {
                drifted_targets.insert(
                    rec.target_path.clone(),
                    format!("expected {expected:?} after sync, found {current:?}"),
                );
            }
        }
    }

    if !drifted_targets.is_empty() && !options.force {
        return Err(StoreError::RollbackDrift {
            snapshot_id: snapshot_id.to_owned(),
            count: drifted_targets.len(),
        });
    }

    let current_manifest = read_manifest_unchecked(&scope_layout)?;

    // 2. Optionally capture a safety snapshot of current state before rolling back
    //    (without pruning yet so `snap_dir` can never be deleted before restoration finishes).
    let safety_snapshot_id = if options.create_safety_snapshot {
        let safety_targets: Vec<(PathBuf, Option<ObservedTargetState>)> = snap_doc
            .targets
            .iter()
            .map(|rec| (rec.target_path.clone(), Some(observed_state_for_backup(&rec.before))))
            .collect();
        let (_, safety_doc) = capture_sync_snapshot(
            layout,
            &scope_layout,
            "pre-rollback",
            snap_doc.agents.clone(),
            &current_manifest,
            &safety_targets,
        )?;
        Some(safety_doc.snapshot_id)
    } else {
        None
    };

    // 3. Restore all target paths in reverse order.
    let (restored_targets, removed_targets) =
        restore_records_in_reverse(&snap_dir, &snap_doc.targets)?;

    // 4. Merge `manifest_before` scoped to `snap_doc.targets` into `current_manifest`
    //    so targets managed by later syncs are never dropped.
    let mut restored_manifest = current_manifest;
    let target_paths: BTreeSet<&PathBuf> =
        snap_doc.targets.iter().map(|rec| &rec.target_path).collect();
    let before_by_path: BTreeMap<PathBuf, ManagedEntry> = snap_doc
        .manifest_before
        .into_iter()
        .map(|entry| (entry.target_path.clone(), entry))
        .collect();

    for path in target_paths {
        match before_by_path.get(path) {
            Some(prev_entry) => restored_manifest.insert(prev_entry.clone()),
            None => {
                restored_manifest.remove(path);
            }
        }
    }
    let manifest_entries_restored = restored_manifest.len();
    write_manifest_locked(layout, &scope_layout, &restored_manifest)?;

    // 5. Prune oldest snapshots only after rollback + manifest restore have succeeded,
    //    protecting both the restored snapshot and the newly created safety snapshot.
    let mut protected: Vec<&str> = vec![snap_doc.snapshot_id.as_str()];
    if let Some(safety_id) = safety_snapshot_id.as_deref() {
        protected.push(safety_id);
    }
    prune_old_sync_snapshots(&scope_layout.sync_backups_dir(), max_sync_backups, &protected)?;

    Ok(RollbackReport {
        restored_snapshot_id: snap_doc.snapshot_id,
        safety_snapshot_id,
        restored_targets,
        removed_targets,
        manifest_entries_restored,
        drifted_targets,
    })
}

fn execute_single_op(op: &SyncOp) -> Result<()> {
    let target = &op.target_path;
    match &op.kind {
        SyncOpKind::CreateFile { bytes, .. } | SyncOpKind::UpdateFile { bytes, .. } => {
            atomic_write_file_in_parent(target, bytes, None)
        }
        SyncOpKind::RemoveFile { .. } => remove_file_or_symlink(target),
        SyncOpKind::CreateSymlink { link_target }
        | SyncOpKind::UpdateSymlink {
            new_target: link_target,
            ..
        } => atomic_write_symlink_in_parent(target, link_target),
        SyncOpKind::RemoveSymlink { .. } => remove_file_or_symlink(target),
        SyncOpKind::CreateDirCopy { source_dir, .. }
        | SyncOpKind::UpdateDirCopy { source_dir, .. } => {
            atomic_replace_dir_in_parent(target, source_dir)
        }
        SyncOpKind::RemoveDirCopy { .. } => remove_dir_in_parent(target),
        SyncOpKind::ReplaceEntry { payload } => {
            remove_any_entry(target)?;
            match payload {
                DesiredPayload::File { bytes, .. } => {
                    atomic_write_file_in_parent(target, bytes, None)
                }
                DesiredPayload::SkillSymlink { source_dir } => {
                    atomic_write_symlink_in_parent(target, source_dir)
                }
                DesiredPayload::SkillDirCopy { source_dir, .. } => {
                    atomic_replace_dir_in_parent(target, source_dir)
                }
            }
        }
    }
}

fn restore_records_in_reverse(
    snap_dir: &Path,
    records: &[BackupTargetRecord],
) -> Result<(usize, usize)> {
    let mut restored = 0usize;
    let mut removed = 0usize;

    for rec in records.iter().rev() {
        match &rec.before {
            BackupEntryState::Missing => {
                remove_any_entry(&rec.target_path)?;
                removed += 1;
            }
            BackupEntryState::File {
                backup_rel_path,
                mode,
                ..
            } => {
                let src = snap_dir.join(backup_rel_path);
                let bytes = fs::read(&src).map_err(|err| StoreError::io("read backup", &src, err))?;
                // If target is currently a directory or symlink, clear it first.
                if let Ok(meta) = fs::symlink_metadata(&rec.target_path)
                    && (meta.is_dir() || meta.file_type().is_symlink())
                {
                    remove_any_entry(&rec.target_path)?;
                }
                atomic_write_file_in_parent(&rec.target_path, &bytes, *mode)?;
                restored += 1;
            }
            BackupEntryState::Symlink { link_target } => {
                if let Ok(meta) = fs::symlink_metadata(&rec.target_path)
                    && meta.is_dir()
                {
                    remove_dir_in_parent(&rec.target_path)?;
                }
                atomic_write_symlink_in_parent(&rec.target_path, link_target)?;
                restored += 1;
            }
            BackupEntryState::Dir {
                backup_rel_path, ..
            } => {
                let src = snap_dir.join(backup_rel_path);
                if let Ok(meta) = fs::symlink_metadata(&rec.target_path)
                    && !meta.is_dir()
                {
                    remove_file_or_symlink(&rec.target_path)?;
                }
                atomic_replace_dir_in_parent(&rec.target_path, &src)?;
                restored += 1;
            }
        }
    }

    Ok((restored, removed))
}

fn atomic_write_file_in_parent(target: &Path, bytes: &[u8], mode: Option<u32>) -> Result<()> {
    let parent = target.parent().ok_or_else(|| StoreError::UnsafePath {
        path: target.to_path_buf(),
        reason: "target file has no parent directory",
    })?;
    fs::create_dir_all(parent).map_err(|err| StoreError::io("create_dir_all", parent, err))?;

    // Preserve existing regular file permissions when updating; default to 0644 for new files.
    let effective_mode = mode.or_else(|| existing_regular_file_mode(target)).or(Some(0o644));

    let mut tmp = NamedTempFile::new_in(parent)
        .map_err(|err| StoreError::io("create temp file", parent, err))?;
    tmp.write_all(bytes)
        .map_err(|err| StoreError::io("write temp file", tmp.path(), err))?;
    apply_optional_mode(tmp.path(), effective_mode)?;
    tmp.as_file()
        .sync_all()
        .map_err(|err| StoreError::io("sync temp file", tmp.path(), err))?;

    tmp.persist(target)
        .map_err(|err| StoreError::io("persist temp file", target, err.error))?;
    sync_dir(parent)?;
    Ok(())
}

#[cfg(unix)]
fn existing_regular_file_mode(path: &Path) -> Option<u32> {
    use std::os::unix::fs::PermissionsExt;
    let meta = fs::symlink_metadata(path).ok()?;
    if meta.is_file() {
        Some(meta.permissions().mode() & 0o777)
    } else {
        None
    }
}

#[cfg(not(unix))]
fn existing_regular_file_mode(_path: &Path) -> Option<u32> {
    None
}

#[cfg(unix)]
fn apply_optional_mode(path: &Path, mode: Option<u32>) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    if let Some(m) = mode {
        fs::set_permissions(path, fs::Permissions::from_mode(m))
            .map_err(|err| StoreError::io("set_permissions", path, err))?;
    }
    Ok(())
}

#[cfg(not(unix))]
fn apply_optional_mode(_path: &Path, _mode: Option<u32>) -> Result<()> {
    Ok(())
}

#[cfg(unix)]
fn atomic_write_symlink_in_parent(target: &Path, link_target: &Path) -> Result<()> {
    use std::os::unix::fs::symlink;

    let parent = target.parent().ok_or_else(|| StoreError::UnsafePath {
        path: target.to_path_buf(),
        reason: "target symlink has no parent directory",
    })?;
    fs::create_dir_all(parent).map_err(|err| StoreError::io("create_dir_all", parent, err))?;

    let pid = std::process::id();
    for _ in 0..1024 {
        let counter = TMP_LINK_COUNTER.fetch_add(1, Ordering::Relaxed);
        let tmp_link = parent.join(format!(".patchbay-link-{pid}-{counter}"));
        match symlink(link_target, &tmp_link) {
            Ok(()) => {
                if let Err(err) = fs::rename(&tmp_link, target) {
                    let _ = fs::remove_file(&tmp_link);
                    return Err(StoreError::io("rename symlink", target, err));
                }
                sync_dir(parent)?;
                return Ok(());
            }
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(StoreError::io("symlink", &tmp_link, err)),
        }
    }

    Err(StoreError::io(
        "symlink",
        target,
        io::Error::new(
            io::ErrorKind::AlreadyExists,
            "failed to allocate temporary symlink path",
        ),
    ))
}

#[cfg(not(unix))]
fn atomic_write_symlink_in_parent(target: &Path, _link_target: &Path) -> Result<()> {
    Err(StoreError::UnsafePath {
        path: target.to_path_buf(),
        reason: "symlink sync strategy is only supported on Unix platforms",
    })
}

fn atomic_replace_dir_in_parent(target: &Path, source_dir: &Path) -> Result<()> {
    let parent = target.parent().ok_or_else(|| StoreError::UnsafePath {
        path: target.to_path_buf(),
        reason: "target directory has no parent directory",
    })?;
    fs::create_dir_all(parent).map_err(|err| StoreError::io("create_dir_all", parent, err))?;

    let staging_parent = tempfile::Builder::new()
        .prefix(".patchbay-dir-")
        .tempdir_in(parent)
        .map_err(|err| StoreError::io("create temp dir", parent, err))?;
    let staged_dir = staging_parent.path().join("new");
    copy_tree_safe(source_dir, &staged_dir, false)?;

    match fs::symlink_metadata(target) {
        Ok(meta) if meta.is_dir() => {
            let old_slot = staging_parent.path().join("old");
            fs::rename(target, &old_slot).map_err(|err| StoreError::io("rename", target, err))?;
            if let Err(err) = fs::rename(&staged_dir, target) {
                let _ = fs::rename(&old_slot, target);
                return Err(StoreError::io("rename", target, err));
            }
        }
        Ok(_) => {
            remove_file_or_symlink(target)?;
            fs::rename(&staged_dir, target)
                .map_err(|err| StoreError::io("rename", target, err))?;
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            fs::rename(&staged_dir, target)
                .map_err(|err| StoreError::io("rename", target, err))?;
        }
        Err(err) => return Err(StoreError::io("symlink_metadata", target, err)),
    }

    sync_dir(parent)?;
    drop(staging_parent);
    Ok(())
}

fn remove_file_or_symlink(target: &Path) -> Result<()> {
    match fs::remove_file(target) {
        Ok(()) => {
            if let Some(parent) = target.parent() {
                sync_dir(parent)?;
            }
            Ok(())
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(StoreError::io("remove_file", target, err)),
    }
}

fn remove_dir_in_parent(target: &Path) -> Result<()> {
    match fs::symlink_metadata(target) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(StoreError::io("symlink_metadata", target, err)),
        Ok(_) => {}
    }

    let parent = target.parent().ok_or_else(|| StoreError::UnsafePath {
        path: target.to_path_buf(),
        reason: "target directory has no parent directory",
    })?;
    let staging_parent = tempfile::Builder::new()
        .prefix(".patchbay-rm-")
        .tempdir_in(parent)
        .map_err(|err| StoreError::io("create temp dir", parent, err))?;
    let staged = staging_parent.path().join("old");
    fs::rename(target, &staged).map_err(|err| StoreError::io("rename", target, err))?;
    sync_dir(parent)?;
    drop(staging_parent);
    Ok(())
}

fn remove_any_entry(target: &Path) -> Result<()> {
    let meta = match fs::symlink_metadata(target) {
        Ok(m) => m,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(StoreError::io("symlink_metadata", target, err)),
    };

    if meta.file_type().is_symlink() || meta.is_file() {
        remove_file_or_symlink(target)
    } else if meta.is_dir() {
        remove_dir_in_parent(target)
    } else {
        Err(StoreError::UnsafePath {
            path: target.to_path_buf(),
            reason: "cannot remove unsupported special filesystem entry",
        })
    }
}

fn expected_after_state(kind: &SyncOpKind) -> ObservedTargetState {
    match kind {
        SyncOpKind::CreateFile { content_hash, .. }
        | SyncOpKind::UpdateFile {
            new_hash: content_hash,
            ..
        } => ObservedTargetState::File {
            content_hash: content_hash.clone(),
        },
        SyncOpKind::CreateSymlink { link_target }
        | SyncOpKind::UpdateSymlink {
            new_target: link_target,
            ..
        } => ObservedTargetState::Symlink {
            link_target: link_target.clone(),
        },
        SyncOpKind::CreateDirCopy { content_hash, .. }
        | SyncOpKind::UpdateDirCopy {
            new_hash: content_hash,
            ..
        } => ObservedTargetState::Dir {
            content_hash: content_hash.clone(),
        },
        SyncOpKind::RemoveFile { .. }
        | SyncOpKind::RemoveSymlink { .. }
        | SyncOpKind::RemoveDirCopy { .. } => ObservedTargetState::Missing,
        SyncOpKind::ReplaceEntry { payload } => match payload {
            DesiredPayload::File { content_hash, .. } => ObservedTargetState::File {
                content_hash: content_hash.clone(),
            },
            DesiredPayload::SkillSymlink { source_dir } => ObservedTargetState::Symlink {
                link_target: source_dir.clone(),
            },
            DesiredPayload::SkillDirCopy { content_hash, .. } => ObservedTargetState::Dir {
                content_hash: content_hash.clone(),
            },
        },
    }
}

fn update_manifest_for_op(manifest: &mut SyncManifest, op: &SyncOp, now_secs: u64) {
    match expected_after_state(&op.kind) {
        ObservedTargetState::Missing => {
            manifest.remove(&op.target_path);
        }
        ObservedTargetState::File { content_hash } => {
            manifest.insert(ManagedEntry {
                agent: op.agent,
                resource_kind: op.resource_kind,
                slug: op.slug.clone(),
                target_path: op.target_path.clone(),
                entry_kind: ManagedEntryKind::File,
                content_hash: Some(content_hash),
                symlink_target: None,
                last_synced_unix_secs: now_secs,
            });
        }
        ObservedTargetState::Symlink { link_target } => {
            manifest.insert(ManagedEntry {
                agent: op.agent,
                resource_kind: op.resource_kind,
                slug: op.slug.clone(),
                target_path: op.target_path.clone(),
                entry_kind: ManagedEntryKind::Symlink,
                content_hash: None,
                symlink_target: Some(link_target),
                last_synced_unix_secs: now_secs,
            });
        }
        ObservedTargetState::Dir { content_hash } => {
            manifest.insert(ManagedEntry {
                agent: op.agent,
                resource_kind: op.resource_kind,
                slug: op.slug.clone(),
                target_path: op.target_path.clone(),
                entry_kind: ManagedEntryKind::DirCopy,
                content_hash: Some(content_hash),
                symlink_target: None,
                last_synced_unix_secs: now_secs,
            });
        }
        ObservedTargetState::Other => {
            unreachable!("sync ops never target ObservedTargetState::Other")
        }
    }
}

fn observed_state_for_backup(state: &BackupEntryState) -> ObservedTargetState {
    match state {
        BackupEntryState::Missing => ObservedTargetState::Missing,
        BackupEntryState::File { content_hash, .. } => ObservedTargetState::File {
            content_hash: content_hash.clone(),
        },
        BackupEntryState::Symlink { link_target } => ObservedTargetState::Symlink {
            link_target: link_target.clone(),
        },
        BackupEntryState::Dir { content_hash, .. } => ObservedTargetState::Dir {
            content_hash: content_hash.clone(),
        },
    }
}

fn validate_target_path(path: &Path) -> Result<()> {
    if !path.is_absolute() {
        return Err(StoreError::UnsafePath {
            path: path.to_path_buf(),
            reason: "sync target path must be absolute",
        });
    }
    if path.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err(StoreError::UnsafePath {
            path: path.to_path_buf(),
            reason: "sync target path must not contain `..`",
        });
    }
    Ok(())
}

fn op_label(kind: &SyncOpKind) -> &'static str {
    match kind {
        SyncOpKind::CreateFile { .. } => "create_file",
        SyncOpKind::UpdateFile { .. } => "update_file",
        SyncOpKind::RemoveFile { .. } => "remove_file",
        SyncOpKind::CreateSymlink { .. } => "create_symlink",
        SyncOpKind::UpdateSymlink { .. } => "update_symlink",
        SyncOpKind::RemoveSymlink { .. } => "remove_symlink",
        SyncOpKind::CreateDirCopy { .. } => "create_dir_copy",
        SyncOpKind::UpdateDirCopy { .. } => "update_dir_copy",
        SyncOpKind::RemoveDirCopy { .. } => "remove_dir_copy",
        SyncOpKind::ReplaceEntry { .. } => "replace_entry",
    }
}

fn unix_now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
