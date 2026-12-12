use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::error::{Result, StoreError};
use crate::paths::{ScopeLayout, StoreLayout};
use crate::store::atomic::{LockGuard, acquire_exclusive_lock};
use crate::sync::backup::{
    DEFAULT_MAX_SYNC_BACKUPS, SyncSnapshotDoc, capture_sync_snapshot, prune_old_sync_snapshots,
};
use crate::sync::fs_ops::{
    atomic_replace_dir_in_parent, atomic_write_file_in_parent, atomic_write_symlink_in_parent,
    remove_any_entry, remove_dir_in_parent, remove_file_or_symlink,
};
use crate::sync::manifest::{
    ManagedEntry, ManagedEntryState, SyncManifest, read_manifest_unchecked, write_manifest_locked,
};
use crate::sync::observe::observe_target;
use crate::sync::rollback::restore_records_in_reverse;
use crate::sync::types::{
    ApplyReport, DesiredPayload, ObservedTargetState, SyncOp, SyncOpKind, SyncPlan,
};

/// Applies a computed [`SyncPlan`] atomically with pre-sync backup and automatic rollback on error.
///
/// - Refuses to mutate disk if `plan.has_conflicts()`.
/// - Verifies that every target's on-disk pre-image still matches `op.expected_before` (TOCTOU guard).
/// - Captures a timestamped backup snapshot before applying any mutations.
/// - Rolls back already-applied operations automatically if any operation fails mid-apply.
pub fn apply_sync_plan(layout: &StoreLayout, plan: &SyncPlan) -> Result<ApplyReport> {
    apply_sync_plan_with_retention(layout, plan, DEFAULT_MAX_SYNC_BACKUPS)
}

/// Typestate phases enforcing the transactional apply pipeline:
/// `LockedApply -> VerifiedApply -> BackedUpApply -> AppliedOps -> ApplyReport`.
struct LockedApply<'a> {
    layout: &'a StoreLayout,
    scope_layout: ScopeLayout,
    plan: &'a SyncPlan,
    _lock: LockGuard,
    manifest: SyncManifest,
}

struct VerifiedApply<'a> {
    locked: LockedApply<'a>,
}

struct BackedUpApply<'a> {
    locked: LockedApply<'a>,
    snap_dir: PathBuf,
    snap_doc: SyncSnapshotDoc,
}

struct AppliedOps<'a> {
    backed_up: BackedUpApply<'a>,
    created: usize,
    updated: usize,
    removed: usize,
}

impl<'a> LockedApply<'a> {
    fn lock(layout: &'a StoreLayout, plan: &'a SyncPlan) -> Result<Self> {
        if plan.has_conflicts() {
            return Err(StoreError::SyncConflicts {
                count: plan.conflicts.len(),
            });
        }
        let scope_layout = layout.scope_layout(&plan.scope)?;
        let _lock = acquire_exclusive_lock(&layout.lock_file())?;
        let manifest = read_manifest_unchecked(&scope_layout)?;
        Ok(Self {
            layout,
            scope_layout,
            plan,
            _lock,
            manifest,
        })
    }

    fn verify_preconditions(self) -> Result<VerifiedApply<'a>> {
        for op in &self.plan.ops {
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
        Ok(VerifiedApply { locked: self })
    }
}

impl<'a> VerifiedApply<'a> {
    fn capture_backup(self) -> Result<BackedUpApply<'a>> {
        let backup_targets: Vec<(PathBuf, Option<ObservedTargetState>)> = self
            .locked
            .plan
            .ops
            .iter()
            .map(|op| (op.target_path.clone(), Some(expected_after_state(&op.kind))))
            .collect();

        let (snap_dir, snap_doc) = capture_sync_snapshot(
            self.locked.layout,
            &self.locked.scope_layout,
            "sync",
            self.locked.plan.agents.clone(),
            &self.locked.manifest,
            &backup_targets,
        )?;

        Ok(BackedUpApply {
            locked: self.locked,
            snap_dir,
            snap_doc,
        })
    }
}

impl<'a> BackedUpApply<'a> {
    fn execute_ops(mut self) -> Result<AppliedOps<'a>> {
        let now_secs = unix_now_secs();
        let mut created = 0usize;
        let mut updated = 0usize;
        let mut removed = 0usize;

        for (idx, op) in self.locked.plan.ops.iter().enumerate() {
            if let Err(err) = execute_single_op(op) {
                let rollback_res =
                    restore_records_in_reverse(&self.snap_dir, &self.snap_doc.targets[..=idx]);
                let rollback_status = match rollback_res {
                    Ok(_) => format!(
                        "restored {} target(s) from {}",
                        idx + 1,
                        self.snap_doc.snapshot_id
                    ),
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

            update_manifest_for_op(&mut self.locked.manifest, op, now_secs);
        }

        Ok(AppliedOps {
            backed_up: self,
            created,
            updated,
            removed,
        })
    }
}

impl<'a> AppliedOps<'a> {
    fn commit_manifest_and_prune(self, max_sync_backups: usize) -> Result<ApplyReport> {
        let BackedUpApply {
            locked,
            snap_dir,
            snap_doc,
        } = self.backed_up;

        if let Err(err) =
            write_manifest_locked(locked.layout, &locked.scope_layout, &locked.manifest)
        {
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
                path: locked.scope_layout.manifest_file(),
                message: err.to_string(),
                rollback_status,
            });
        }

        prune_old_sync_snapshots(
            &locked.scope_layout.sync_backups_dir(),
            max_sync_backups,
            &[snap_doc.snapshot_id.as_str()],
        )?;

        Ok(ApplyReport {
            scope: locked.plan.scope.clone(),
            backup_snapshot_id: Some(snap_doc.snapshot_id),
            applied_ops: locked.plan.ops.len(),
            created: self.created,
            updated: self.updated,
            removed: self.removed,
            manifest_entries: locked.manifest.len(),
        })
    }
}

/// Same as [`apply_sync_plan`], with a configurable backup snapshot retention count.
pub fn apply_sync_plan_with_retention(
    layout: &StoreLayout,
    plan: &SyncPlan,
    max_sync_backups: usize,
) -> Result<ApplyReport> {
    let locked = LockedApply::lock(layout, plan)?;
    if locked.plan.ops.is_empty() {
        return Ok(ApplyReport {
            scope: locked.plan.scope.clone(),
            backup_snapshot_id: None,
            applied_ops: 0,
            created: 0,
            updated: 0,
            removed: 0,
            manifest_entries: locked.manifest.len(),
        });
    }

    locked
        .verify_preconditions()?
        .capture_backup()?
        .execute_ops()?
        .commit_manifest_and_prune(max_sync_backups)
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
                state: ManagedEntryState::File { content_hash },
                last_synced_unix_secs: now_secs,
            });
        }
        ObservedTargetState::Symlink { link_target } => {
            manifest.insert(ManagedEntry {
                agent: op.agent,
                resource_kind: op.resource_kind,
                slug: op.slug.clone(),
                target_path: op.target_path.clone(),
                state: ManagedEntryState::Symlink {
                    symlink_target: link_target,
                },
                last_synced_unix_secs: now_secs,
            });
        }
        ObservedTargetState::Dir { content_hash } => {
            manifest.insert(ManagedEntry {
                agent: op.agent,
                resource_kind: op.resource_kind,
                slug: op.slug.clone(),
                target_path: op.target_path.clone(),
                state: ManagedEntryState::DirCopy { content_hash },
                last_synced_unix_secs: now_secs,
            });
        }
        ObservedTargetState::Other => {
            unreachable!("sync ops never target ObservedTargetState::Other")
        }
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
