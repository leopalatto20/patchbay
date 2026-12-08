use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{ResourceKind, Result, StoreError};
use crate::model::{AgentId, Scope};
use crate::paths::{ScopeLayout, StoreLayout};
use crate::slug::Slug;
use crate::store::atomic::{acquire_shared_lock, atomic_write_bytes};
use crate::store::config::{SCHEMA_VERSION, check_schema_version, normalize_toml_output};

/// Filesystem kind recorded for a managed target in `manifest.toml`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ManagedEntryKind {
    File,
    Symlink,
    DirCopy,
}

/// A single target path tracked in PatchBay's per-scope sync manifest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManagedEntry {
    pub agent: AgentId,
    pub resource_kind: ResourceKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slug: Option<Slug>,
    pub target_path: PathBuf,
    pub entry_kind: ManagedEntryKind,
    /// BLAKE3 hex hash for `File` or `DirCopy` targets.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_hash: Option<String>,
    /// Link target path for `Symlink` targets.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub symlink_target: Option<PathBuf>,
    pub last_synced_unix_secs: u64,
}

/// Per-scope sync manifest persisted at `<scope_root>/manifest.toml`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SyncManifest {
    pub entries: BTreeMap<PathBuf, ManagedEntry>,
}

impl SyncManifest {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn get(&self, path: &Path) -> Option<&ManagedEntry> {
        self.entries.get(path)
    }

    pub fn insert(&mut self, entry: ManagedEntry) {
        self.entries.insert(entry.target_path.clone(), entry);
    }

    pub fn remove(&mut self, path: &Path) -> Option<ManagedEntry> {
        self.entries.remove(path)
    }

    pub fn managed_paths(&self) -> BTreeSet<PathBuf> {
        self.entries.keys().cloned().collect()
    }

    pub fn entries_for_agent(&self, agent: AgentId) -> impl Iterator<Item = &ManagedEntry> {
        self.entries.values().filter(move |e| e.agent == agent)
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ManifestDoc {
    schema_version: u32,
    #[serde(default)]
    entries: Vec<ManagedEntry>,
}

/// Loads the sync manifest for `scope` under a shared store lock.
///
/// Returns an empty `SyncManifest` if `manifest.toml` does not exist yet (never creates files).
pub fn load_manifest(layout: &StoreLayout, scope: &Scope) -> Result<SyncManifest> {
    let scope_layout = layout.scope_layout(scope)?;
    let _lock = acquire_shared_lock(&layout.lock_file())?;
    read_manifest_unchecked(&scope_layout)
}

pub(crate) fn read_manifest_unchecked(scope_layout: &ScopeLayout) -> Result<SyncManifest> {
    let path = scope_layout.manifest_file();
    match fs::read_to_string(&path) {
        Ok(raw) => parse_manifest(&raw, &path),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(SyncManifest::default()),
        Err(err) => Err(StoreError::io("read_to_string", &path, err)),
    }
}

pub(crate) fn write_manifest_locked(
    layout: &StoreLayout,
    scope_layout: &ScopeLayout,
    manifest: &SyncManifest,
) -> Result<()> {
    let path = scope_layout.manifest_file();
    let serialized = serialize_manifest(manifest, &path)?;
    atomic_write_bytes(&path, &layout.tmp_dir(), serialized.as_bytes())
}

pub(crate) fn parse_manifest(raw: &str, path: &Path) -> Result<SyncManifest> {
    check_schema_version(raw, path)?;
    let doc: ManifestDoc = toml::from_str(raw).map_err(|err| StoreError::Config {
        path: path.to_path_buf(),
        message: err.to_string(),
    })?;

    let mut entries = BTreeMap::new();
    for entry in doc.entries {
        entries.insert(entry.target_path.clone(), entry);
    }
    Ok(SyncManifest { entries })
}

pub(crate) fn serialize_manifest(manifest: &SyncManifest, path: &Path) -> Result<String> {
    let mut entries: Vec<ManagedEntry> = manifest.entries.values().cloned().collect();
    entries.sort_by(|a, b| (a.agent, &a.target_path).cmp(&(b.agent, &b.target_path)));

    let doc = ManifestDoc {
        schema_version: SCHEMA_VERSION,
        entries,
    };

    let serialized = toml::to_string_pretty(&doc).map_err(|err| StoreError::Config {
        path: path.to_path_buf(),
        message: err.to_string(),
    })?;

    Ok(normalize_toml_output(serialized))
}
