use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use crate::error::{Result, StoreError};
use crate::model::Scope;
use crate::paths::{ScopeLayout, StoreLayout};
use crate::store::atomic::{LockGuard, acquire_exclusive_lock};
use crate::sync::backup::{
    BackupEntryState, BackupTargetRecord, DEFAULT_MAX_SYNC_BACKUPS, SyncSnapshotDoc,
    capture_sync_snapshot, load_snapshot_for_id, prune_old_sync_snapshots,
};
use crate::sync::fs_ops::{
    atomic_replace_dir_in_parent, atomic_write_file_in_parent, atomic_write_symlink_in_parent,
    remove_any_entry, remove_dir_in_parent, remove_file_or_symlink,
};
use crate::sync::manifest::{ManagedEntry, read_manifest_unchecked, write_manifest_locked};
use crate::sync::observe::observe_target;
use crate::sync::types::{ObservedTargetState, RollbackOptions, RollbackReport};

/// Restores all targets and `manifest.toml` entries covered by a retained sync backup snapshot.
pub fn rollback_sync(
    layout: &StoreLayout,
    scope: &Scope,
    snapshot_id: &str,
    options: &RollbackOptions,
) -> Result<RollbackReport> {
    rollback_sync_with_retention(layout, scope, snapshot_id, options, DEFAULT_MAX_SYNC_BACKUPS)
}

/// Typestate phases enforcing the transactional rollback pipeline:
/// `LockedRollback -> VerifiedRollback -> SafetyBackedUpRollback -> RestoredRollback -> RollbackReport`.
struct LockedRollback<'a> {
    layout: &'a StoreLayout,
    scope_layout: ScopeLayout,
    _lock: LockGuard,
    snap_dir: PathBuf,
    snap_doc: SyncSnapshotDoc,
}

struct VerifiedRollback<'a> {
    locked: LockedRollback<'a>,
    drifted_targets: BTreeMap<PathBuf, String>,
    current_manifest: crate::sync::manifest::SyncManifest,
}

enum SafetyBackup {
    Skipped,
    Captured {
        snap_dir: PathBuf,
        snap_doc: SyncSnapshotDoc,
    },
}

struct SafetyBackedUpRollback<'a> {
    verified: VerifiedRollback<'a>,
    safety: SafetyBackup,
}

struct RestoredRollback<'a> {
    backed_up: SafetyBackedUpRollback<'a>,
    restored_targets: usize,
    removed_targets: usize,
}

impl<'a> LockedRollback<'a> {
    fn lock(layout: &'a StoreLayout, scope: &Scope, snapshot_id: &str) -> Result<Self> {
        let scope_layout = layout.scope_layout(scope)?;
        // Avoid creating the store directory or lock file if the store has never been initialized.
        if !layout.root().exists() {
            return Err(StoreError::SyncBackupNotFound {
                snapshot_id: snapshot_id.to_owned(),
            });
        }
        let _lock = acquire_exclusive_lock(&layout.lock_file())?;
        let (snap_dir, snap_doc) = load_snapshot_for_id(&scope_layout, snapshot_id)?;
        Ok(Self {
            layout,
            scope_layout,
            _lock,
            snap_dir,
            snap_doc,
        })
    }

    fn verify_drift(self, snapshot_id: &str, force: bool) -> Result<VerifiedRollback<'a>> {
        let mut drifted_targets = BTreeMap::new();
        for rec in &self.snap_doc.targets {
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

        if !drifted_targets.is_empty() && !force {
            return Err(StoreError::RollbackDrift {
                snapshot_id: snapshot_id.to_owned(),
                count: drifted_targets.len(),
            });
        }

        let current_manifest = read_manifest_unchecked(&self.scope_layout)?;
        Ok(VerifiedRollback {
            locked: self,
            drifted_targets,
            current_manifest,
        })
    }
}

impl<'a> VerifiedRollback<'a> {
    fn capture_safety_snapshot(self, create_safety: bool) -> Result<SafetyBackedUpRollback<'a>> {
        let safety = if create_safety {
            let safety_targets: Vec<(PathBuf, Option<ObservedTargetState>)> = self
                .locked
                .snap_doc
                .targets
                .iter()
                .map(|rec| {
                    (
                        rec.target_path.clone(),
                        Some(observed_state_for_backup(&rec.before)),
                    )
                })
                .collect();
            let (snap_dir, snap_doc) = capture_sync_snapshot(
                self.locked.layout,
                &self.locked.scope_layout,
                "pre-rollback",
                self.locked.snap_doc.agents.clone(),
                &self.current_manifest,
                &safety_targets,
            )?;
            SafetyBackup::Captured { snap_dir, snap_doc }
        } else {
            SafetyBackup::Skipped
        };

        Ok(SafetyBackedUpRollback {
            verified: self,
            safety,
        })
    }
}

impl<'a> SafetyBackedUpRollback<'a> {
    fn restore_targets(self) -> Result<RestoredRollback<'a>> {
        let (restored_targets, removed_targets) = restore_records_in_reverse(
            &self.verified.locked.snap_dir,
            &self.verified.locked.snap_doc.targets,
        )?;
        Ok(RestoredRollback {
            backed_up: self,
            restored_targets,
            removed_targets,
        })
    }
}

impl<'a> RestoredRollback<'a> {
    fn commit_manifest_and_prune(self, max_sync_backups: usize) -> Result<RollbackReport> {
        let SafetyBackedUpRollback { verified, safety } = self.backed_up;
        let VerifiedRollback {
            locked,
            drifted_targets,
            current_manifest,
        } = verified;

        // Merge `manifest_before` scoped to `snap_doc.targets` into `current_manifest`
        // so targets managed by later syncs are never dropped.
        let mut restored_manifest = current_manifest;
        let target_paths: BTreeSet<&PathBuf> = locked
            .snap_doc
            .targets
            .iter()
            .map(|rec| &rec.target_path)
            .collect();
        let before_by_path: BTreeMap<PathBuf, ManagedEntry> = locked
            .snap_doc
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

        if let Err(err) =
            write_manifest_locked(locked.layout, &locked.scope_layout, &restored_manifest)
        {
            let rollback_status = match &safety {
                SafetyBackup::Captured { snap_dir, snap_doc } => {
                    match restore_records_in_reverse(snap_dir, &snap_doc.targets) {
                        Ok(_) => format!(
                            "reverted {} target(s) from safety snapshot {}",
                            snap_doc.targets.len(),
                            snap_doc.snapshot_id
                        ),
                        Err(rb_err) => format!("partial safety-rollback error: {rb_err}"),
                    }
                }
                SafetyBackup::Skipped => "no safety snapshot was requested".to_owned(),
            };
            return Err(StoreError::SyncApplyFailed {
                operation: "write_manifest",
                path: locked.scope_layout.manifest_file(),
                message: err.to_string(),
                rollback_status,
            });
        }

        let safety_snapshot_id = match safety {
            SafetyBackup::Captured { snap_doc, .. } => Some(snap_doc.snapshot_id),
            SafetyBackup::Skipped => None,
        };

        // Prune oldest snapshots only after rollback + manifest restore have succeeded,
        // protecting both the restored snapshot and the newly created safety snapshot.
        let mut protected: Vec<&str> = vec![locked.snap_doc.snapshot_id.as_str()];
        if let Some(safety_id) = safety_snapshot_id.as_deref() {
            protected.push(safety_id);
        }
        prune_old_sync_snapshots(
            &locked.scope_layout.sync_backups_dir(),
            max_sync_backups,
            &protected,
        )?;

        Ok(RollbackReport {
            restored_snapshot_id: locked.snap_doc.snapshot_id,
            safety_snapshot_id,
            restored_targets: self.restored_targets,
            removed_targets: self.removed_targets,
            manifest_entries_restored,
            drifted_targets,
        })
    }
}

/// Same as [`rollback_sync`], with a configurable backup snapshot retention count.
pub fn rollback_sync_with_retention(
    layout: &StoreLayout,
    scope: &Scope,
    snapshot_id: &str,
    options: &RollbackOptions,
    max_sync_backups: usize,
) -> Result<RollbackReport> {
    LockedRollback::lock(layout, scope, snapshot_id)?
        .verify_drift(snapshot_id, options.force)?
        .capture_safety_snapshot(options.create_safety_snapshot)?
        .restore_targets()?
        .commit_manifest_and_prune(max_sync_backups)
}

pub(crate) fn restore_records_in_reverse(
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
                let bytes =
                    fs::read(&src).map_err(|err| StoreError::io("read backup", &src, err))?;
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
