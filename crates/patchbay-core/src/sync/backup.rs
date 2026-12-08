use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::error::{Result, StoreError};
use crate::model::{AgentId, Scope};
use crate::paths::{ScopeLayout, StoreLayout};
use crate::store::atomic::{acquire_shared_lock, atomic_write_bytes, copy_tree_safe, sync_dir};
use crate::store::config::{SCHEMA_VERSION, check_schema_version, normalize_toml_output};
use crate::sync::manifest::{ManagedEntry, SyncManifest};
use crate::sync::types::{ObservedTargetState, SyncBackupSummary};

/// Default number of sync backup snapshots retained per scope.
pub const DEFAULT_MAX_SYNC_BACKUPS: usize = 20;

static SYNC_SNAPSHOT_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Pre-sync state of a single target path stored inside a backup snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum BackupEntryState {
    Missing,
    File {
        backup_rel_path: PathBuf,
        content_hash: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mode: Option<u32>,
    },
    Symlink {
        link_target: PathBuf,
    },
    Dir {
        backup_rel_path: PathBuf,
        content_hash: String,
    },
}

/// Record for a single target captured in a sync backup snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BackupTargetRecord {
    pub target_path: PathBuf,
    pub before: BackupEntryState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_after: Option<ObservedTargetState>,
}

/// Persisted `snapshot.toml` inside `backups/sync/<scope-id>/<snapshot-id>/`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SyncSnapshotDoc {
    pub schema_version: u32,
    pub snapshot_id: String,
    pub created_at_unix_secs: u64,
    pub scope_id: String,
    pub reason: String,
    pub agents: BTreeSet<AgentId>,
    #[serde(default)]
    pub manifest_before: Vec<ManagedEntry>,
    #[serde(default)]
    pub targets: Vec<BackupTargetRecord>,
}

impl SyncSnapshotDoc {
    pub fn summary(&self) -> SyncBackupSummary {
        SyncBackupSummary {
            snapshot_id: self.snapshot_id.clone(),
            created_at_unix_secs: self.created_at_unix_secs,
            scope_id: self.scope_id.clone(),
            reason: self.reason.clone(),
            agents: self.agents.clone(),
            target_count: self.targets.len(),
        }
    }
}

/// Lists retained sync backup snapshots for `scope`, sorted newest-first.
pub fn list_sync_backups(layout: &StoreLayout, scope: &Scope) -> Result<Vec<SyncBackupSummary>> {
    let scope_layout = layout.scope_layout(scope)?;
    let _lock = acquire_shared_lock(&layout.lock_file())?;
    let backups_dir = scope_layout.sync_backups_dir();

    let entries = match fs::read_dir(&backups_dir) {
        Ok(rd) => rd,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => return Err(StoreError::io("read_dir", &backups_dir, err)),
    };

    let mut summaries = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|err| StoreError::io("read_dir entry", &backups_dir, err))?;
        let snap_dir = entry.path();
        let meta_path = snap_dir.join("snapshot.toml");
        if !meta_path.is_file() {
            continue;
        }
        // Skip unreadable/corrupt snapshots so a single broken backup never blocks recovery listing.
        if let Ok(doc) = read_snapshot_doc(&meta_path) {
            summaries.push(doc.summary());
        }
    }

    // Snapshot IDs are zero-padded timestamp strings, so reverse lexical order is newest-first.
    summaries.sort_by(|a, b| b.snapshot_id.cmp(&a.snapshot_id));
    Ok(summaries)
}

pub(crate) fn load_snapshot_for_id(
    scope_layout: &ScopeLayout,
    snapshot_id: &str,
) -> Result<(PathBuf, SyncSnapshotDoc)> {
    // Prevent path traversal via snapshot_id.
    if snapshot_id.is_empty()
        || snapshot_id.contains('/')
        || snapshot_id.contains('\\')
        || snapshot_id == "."
        || snapshot_id == ".."
    {
        return Err(StoreError::SyncBackupNotFound {
            snapshot_id: snapshot_id.to_owned(),
        });
    }

    let snap_dir = scope_layout.sync_backups_dir().join(snapshot_id);
    let meta_path = snap_dir.join("snapshot.toml");
    if !meta_path.is_file() {
        return Err(StoreError::SyncBackupNotFound {
            snapshot_id: snapshot_id.to_owned(),
        });
    }
    let doc = read_snapshot_doc(&meta_path)?;
    Ok((snap_dir, doc))
}

/// Captures a complete pre-mutation backup snapshot of `targets` and `manifest_before`.
///
/// Cleans up the partially created snapshot directory if capture fails. Callers should
/// invoke [`prune_old_sync_snapshots`] only after apply/rollback completes so an active
/// snapshot is never pruned mid-operation.
pub(crate) fn capture_sync_snapshot(
    layout: &StoreLayout,
    scope_layout: &ScopeLayout,
    reason: &str,
    agents: BTreeSet<AgentId>,
    manifest_before: &SyncManifest,
    targets: &[(PathBuf, Option<ObservedTargetState>)],
) -> Result<(PathBuf, SyncSnapshotDoc)> {
    let backups_root = scope_layout.sync_backups_dir();
    let (snapshot_id, created_at_unix_secs, snap_dir) = allocate_snapshot_dir(&backups_root)?;

    let capture_res = (|| -> Result<SyncSnapshotDoc> {
        let data_dir = snap_dir.join("data");
        fs::create_dir_all(&data_dir)
            .map_err(|err| StoreError::io("create_dir_all", &data_dir, err))?;

        let mut records = Vec::with_capacity(targets.len());
        for (idx, (target_path, expected_after)) in targets.iter().enumerate() {
            let before = capture_single_target(&data_dir, idx, target_path)?;
            records.push(BackupTargetRecord {
                target_path: target_path.clone(),
                before,
                expected_after: expected_after.clone(),
            });
        }
        sync_dir(&data_dir)?;

        let mut manifest_entries: Vec<ManagedEntry> =
            manifest_before.entries.values().cloned().collect();
        manifest_entries.sort_by(|a, b| (a.agent, &a.target_path).cmp(&(b.agent, &b.target_path)));

        let doc = SyncSnapshotDoc {
            schema_version: SCHEMA_VERSION,
            snapshot_id,
            created_at_unix_secs,
            scope_id: scope_layout.scope_id().to_owned(),
            reason: reason.to_owned(),
            agents,
            manifest_before: manifest_entries,
            targets: records,
        };

        let meta_path = snap_dir.join("snapshot.toml");
        let raw = serialize_snapshot_doc(&doc, &meta_path)?;
        atomic_write_bytes(&meta_path, &layout.tmp_dir(), raw.as_bytes())?;
        Ok(doc)
    })();

    match capture_res {
        Ok(doc) => Ok((snap_dir, doc)),
        Err(err) => {
            let _ = fs::remove_dir_all(&snap_dir);
            Err(err)
        }
    }
}

fn capture_single_target(
    data_dir: &Path,
    idx: usize,
    target_path: &Path,
) -> Result<BackupEntryState> {
    let meta = match fs::symlink_metadata(target_path) {
        Ok(m) => m,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(BackupEntryState::Missing),
        Err(err) => return Err(StoreError::io("symlink_metadata", target_path, err)),
    };

    if meta.file_type().is_symlink() {
        let link_target = fs::read_link(target_path)
            .map_err(|err| StoreError::io("read_link", target_path, err))?;
        return Ok(BackupEntryState::Symlink { link_target });
    }

    if meta.is_file() {
        let rel = PathBuf::from("data").join(format!("item-{idx:04}.file"));
        let dst = data_dir.parent().unwrap_or(data_dir).join(&rel);
        let bytes = fs::read(target_path).map_err(|err| StoreError::io("read", target_path, err))?;
        let content_hash = blake3::hash(&bytes).to_hex().to_string();
        let mut out =
            File::create(&dst).map_err(|err| StoreError::io("create backup file", &dst, err))?;
        out.write_all(&bytes)
            .map_err(|err| StoreError::io("write backup file", &dst, err))?;
        out.sync_all()
            .map_err(|err| StoreError::io("sync backup file", &dst, err))?;
        let mode = file_mode(&meta);
        return Ok(BackupEntryState::File {
            backup_rel_path: rel,
            content_hash,
            mode,
        });
    }

    if meta.is_dir() {
        let rel = PathBuf::from("data").join(format!("item-{idx:04}.dir"));
        let dst = data_dir
            .parent()
            .unwrap_or(data_dir)
            .join(&rel);
        copy_tree_safe(target_path, &dst, false)?;
        let (content_hash, _) = crate::sync::planner::hash_dir_tree(target_path)?;
        return Ok(BackupEntryState::Dir {
            backup_rel_path: rel,
            content_hash,
        });
    }

    Err(StoreError::UnsafePath {
        path: target_path.to_path_buf(),
        reason: "cannot back up unsupported special filesystem entry",
    })
}

#[cfg(unix)]
fn file_mode(meta: &fs::Metadata) -> Option<u32> {
    use std::os::unix::fs::PermissionsExt;
    Some(meta.permissions().mode() & 0o777)
}

#[cfg(not(unix))]
fn file_mode(_meta: &fs::Metadata) -> Option<u32> {
    None
}

fn allocate_snapshot_dir(backups_root: &Path) -> Result<(String, u64, PathBuf)> {
    fs::create_dir_all(backups_root)
        .map_err(|err| StoreError::io("create_dir_all", backups_root, err))?;

    let dur = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let secs = dur.as_secs();
    let nanos = dur.subsec_nanos();
    let pid = std::process::id();

    for _ in 0..1024 {
        let counter = SYNC_SNAPSHOT_COUNTER.fetch_add(1, Ordering::Relaxed);
        let id = format!("{secs:020}-{nanos:09}-{pid:06}-{counter:06}");
        let candidate = backups_root.join(&id);
        match fs::create_dir(&candidate) {
            Ok(()) => return Ok((id, secs, candidate)),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(StoreError::io("create_dir", &candidate, err)),
        }
    }

    Err(StoreError::io(
        "create_dir",
        backups_root,
        io::Error::new(
            io::ErrorKind::AlreadyExists,
            "failed to allocate unique sync backup snapshot directory",
        ),
    ))
}

/// Prunes oldest valid snapshot directories beyond `max_keep` (clamped to at least 1),
/// ignoring stray non-snapshot files (such as `.DS_Store`) and never deleting `protected_ids`.
pub(crate) fn prune_old_sync_snapshots(
    backups_root: &Path,
    max_keep: usize,
    protected_ids: &[&str],
) -> Result<()> {
    let keep = max_keep.max(1);
    let mut snaps = Vec::new();
    let entries = match fs::read_dir(backups_root) {
        Ok(rd) => rd,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(StoreError::io("read_dir", backups_root, err)),
    };

    for entry in entries {
        let entry = entry.map_err(|err| StoreError::io("read_dir entry", backups_root, err))?;
        let ft = entry
            .file_type()
            .map_err(|err| StoreError::io("file_type", entry.path(), err))?;
        if !ft.is_dir() {
            continue;
        }
        let path = entry.path();
        if !path.join("snapshot.toml").is_file() {
            continue;
        }
        if let Some(name) = entry.file_name().to_str() {
            snaps.push((name.to_owned(), path));
        }
    }

    if snaps.len() <= keep {
        return Ok(());
    }

    snaps.sort_by(|a, b| a.0.cmp(&b.0));
    let mut excess = snaps.len() - keep;
    for (name, path) in snaps {
        if excess == 0 {
            break;
        }
        if protected_ids.contains(&name.as_str()) {
            continue;
        }
        fs::remove_dir_all(&path).map_err(|err| StoreError::io("remove_dir_all", &path, err))?;
        excess -= 1;
    }
    Ok(())
}

fn read_snapshot_doc(path: &Path) -> Result<SyncSnapshotDoc> {
    let raw = fs::read_to_string(path).map_err(|err| StoreError::io("read_to_string", path, err))?;
    check_schema_version(&raw, path)?;
    toml::from_str(&raw).map_err(|err| StoreError::Config {
        path: path.to_path_buf(),
        message: err.to_string(),
    })
}

fn serialize_snapshot_doc(doc: &SyncSnapshotDoc, path: &Path) -> Result<String> {
    let serialized = toml::to_string_pretty(doc).map_err(|err| StoreError::Config {
        path: path.to_path_buf(),
        message: err.to_string(),
    })?;
    Ok(normalize_toml_output(serialized))
}
