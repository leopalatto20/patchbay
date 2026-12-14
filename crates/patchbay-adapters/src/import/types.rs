use std::collections::BTreeSet;
use std::io;
use std::path::PathBuf;

use patchbay_core::{AgentId, ResourceKind, Scope, Slug, StoreError};
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// How import handles a slug that already exists in `PatchbayStore`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ImportConflictPolicy {
    /// Leave the existing canonical store entry untouched and record a skip.
    #[default]
    Skip,
    /// Return an [`ImportError::AlreadyExists`] error.
    Fail,
    /// Replace the existing canonical store entry (backing it up via `PatchbayStore`).
    Replace,
}

/// How agent enablement is configured for newly imported resources.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ImportEnablement {
    /// Auto-enable for the agent(s) where the resource was discovered.
    /// Resources found only in `~/.agents/skills/` (no agent observing them) remain disabled.
    #[default]
    DiscoveredAgents,
    /// Import disabled for all agents until explicitly enabled.
    Disabled,
}

/// Configuration for importing discovered skills and prompts into `PatchbayStore`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportOptions {
    pub scope: Scope,
    pub on_conflict: ImportConflictPolicy,
    pub enablement: ImportEnablement,
    /// When `false` (default), unmanaged external symlinks (e.g., external Kiro steering symlinks)
    /// are skipped during batch import and left untouched.
    pub include_external_symlinks: bool,
}

impl Default for ImportOptions {
    fn default() -> Self {
        Self {
            scope: Scope::Global,
            on_conflict: ImportConflictPolicy::Skip,
            enablement: ImportEnablement::DiscoveredAgents,
            include_external_symlinks: false,
        }
    }
}

/// Fatal errors returned by import operations.
#[derive(Debug, Error)]
pub enum ImportError {
    #[error(transparent)]
    Store(#[from] StoreError),

    #[error("I/O error reading source at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },

    #[error("{kind} at {path} is not importable: {reason}")]
    NotImportable {
        kind: ResourceKind,
        path: PathBuf,
        reason: String,
    },

    #[error("{kind} at {path} has no valid slug; provide a slug override")]
    MissingSlug { kind: ResourceKind, path: PathBuf },

    #[error("{kind} `{slug}` already exists in canonical store")]
    AlreadyExists { kind: ResourceKind, slug: Slug },

    #[error("{kind} `{slug}` was not found in discovery report")]
    NotFound { kind: ResourceKind, slug: Slug },
}

/// Reason an item was skipped during import.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum ImportSkipReason {
    AlreadyInStore,
    AlreadyManaged,
    DivergedConflict { paths: Vec<PathBuf> },
    ExternalSymlink,
    NotImportable { reason: String },
}

/// Summary of a single resource imported into `PatchbayStore`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportedItem {
    pub kind: ResourceKind,
    pub slug: Slug,
    pub source_path: PathBuf,
    pub enabled_agents: BTreeSet<AgentId>,
    pub replaced_existing: bool,
}

/// Summary of a single resource skipped during import.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkippedItem {
    pub kind: ResourceKind,
    pub slug: Option<Slug>,
    pub source_path: PathBuf,
    pub reason: ImportSkipReason,
}

/// Outcome of importing a single discovered skill or prompt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImportOutcome {
    Imported(ImportedItem),
    Skipped(SkippedItem),
}

/// Aggregate result of batch-importing a [`crate::discovery::DiscoveryReport`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ImportReport {
    pub imported: Vec<ImportedItem>,
    pub skipped: Vec<SkippedItem>,
}
