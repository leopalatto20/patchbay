use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::error::{Result, StoreError};
use crate::model::{AgentId, ResourceKind, Scope};
use crate::paths::{ScopeLayout, StoreLayout};
use crate::slug::Slug;
use crate::store::atomic::{acquire_shared_lock, atomic_write_bytes};
use crate::toml_util::{SCHEMA_VERSION, parse_versioned_toml, serialize_toml_pretty};

/// Filesystem kind recorded for a managed target in `manifest.toml`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ManagedEntryKind {
    File,
    Symlink,
    DirCopy,
}

/// Tagged on-disk payload state tracked for a managed target in `manifest.toml`.
///
/// Makes invalid combinations (such as a `Symlink` with a `content_hash` or a `File`
/// missing its `content_hash`) unrepresentable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ManagedEntryState {
    File { content_hash: String },
    Symlink { symlink_target: PathBuf },
    DirCopy { content_hash: String },
}

impl ManagedEntryState {
    pub fn kind(&self) -> ManagedEntryKind {
        match self {
            ManagedEntryState::File { .. } => ManagedEntryKind::File,
            ManagedEntryState::Symlink { .. } => ManagedEntryKind::Symlink,
            ManagedEntryState::DirCopy { .. } => ManagedEntryKind::DirCopy,
        }
    }
}

/// A single target path tracked in PatchBay's per-scope sync manifest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManagedEntry {
    pub agent: AgentId,
    pub resource_kind: ResourceKind,
    pub slug: Option<Slug>,
    pub target_path: PathBuf,
    pub state: ManagedEntryState,
    pub last_synced_unix_secs: u64,
}

impl ManagedEntry {
    pub fn entry_kind(&self) -> ManagedEntryKind {
        self.state.kind()
    }
}

/// Wire representation preserving the flat `manifest.toml` / `snapshot.toml` schema
/// with `deny_unknown_fields` while validating variant invariants on deserialization.
// patchbay-lint: allow(parallel-optional-state) -- serde wire DTO for backward-compatible TOML schema
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ManagedEntryWire {
    agent: AgentId,
    resource_kind: ResourceKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    slug: Option<Slug>,
    target_path: PathBuf,
    entry_kind: ManagedEntryKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    content_hash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    symlink_target: Option<PathBuf>,
    last_synced_unix_secs: u64,
}

impl Serialize for ManagedEntry {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        let (entry_kind, content_hash, symlink_target) = match &self.state {
            ManagedEntryState::File { content_hash } => {
                (ManagedEntryKind::File, Some(content_hash.clone()), None)
            }
            ManagedEntryState::Symlink { symlink_target } => {
                (ManagedEntryKind::Symlink, None, Some(symlink_target.clone()))
            }
            ManagedEntryState::DirCopy { content_hash } => {
                (ManagedEntryKind::DirCopy, Some(content_hash.clone()), None)
            }
        };
        ManagedEntryWire {
            agent: self.agent,
            resource_kind: self.resource_kind,
            slug: self.slug.clone(),
            target_path: self.target_path.clone(),
            entry_kind,
            content_hash,
            symlink_target,
            last_synced_unix_secs: self.last_synced_unix_secs,
        }
        .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for ManagedEntry {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        let wire = ManagedEntryWire::deserialize(deserializer)?;
        let state = match wire.entry_kind {
            ManagedEntryKind::File => {
                if wire.symlink_target.is_some() {
                    return Err(D::Error::custom(
                        "file manifest entry must not specify `symlink_target`",
                    ));
                }
                let content_hash = wire
                    .content_hash
                    .ok_or_else(|| D::Error::missing_field("content_hash"))?;
                ManagedEntryState::File { content_hash }
            }
            ManagedEntryKind::Symlink => {
                if wire.content_hash.is_some() {
                    return Err(D::Error::custom(
                        "symlink manifest entry must not specify `content_hash`",
                    ));
                }
                let symlink_target = wire
                    .symlink_target
                    .ok_or_else(|| D::Error::missing_field("symlink_target"))?;
                ManagedEntryState::Symlink { symlink_target }
            }
            ManagedEntryKind::DirCopy => {
                if wire.symlink_target.is_some() {
                    return Err(D::Error::custom(
                        "dir-copy manifest entry must not specify `symlink_target`",
                    ));
                }
                let content_hash = wire
                    .content_hash
                    .ok_or_else(|| D::Error::missing_field("content_hash"))?;
                ManagedEntryState::DirCopy { content_hash }
            }
        };
        Ok(Self {
            agent: wire.agent,
            resource_kind: wire.resource_kind,
            slug: wire.slug,
            target_path: wire.target_path,
            state,
            last_synced_unix_secs: wire.last_synced_unix_secs,
        })
    }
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
    let doc: ManifestDoc = parse_versioned_toml(raw, path)?;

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

    serialize_toml_pretty(&doc, path)
}
