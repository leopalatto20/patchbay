use std::fmt;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::slug::Slug;

/// Kind of canonical resource managed by `PatchbayStore`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ResourceKind {
    Skill,
    Prompt,
}

impl fmt::Display for ResourceKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ResourceKind::Skill => f.write_str("skill"),
            ResourceKind::Prompt => f.write_str("prompt"),
        }
    }
}

/// Errors encountered while splitting or parsing Markdown YAML frontmatter.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum FrontmatterError {
    #[error("missing required YAML frontmatter block")]
    MissingFrontmatter,

    #[error("unclosed YAML frontmatter block (missing closing `---` or `...`)")]
    UnclosedFrontmatter,

    #[error("invalid YAML frontmatter: {0}")]
    Yaml(String),

    #[error("YAML frontmatter must be a mapping")]
    NotAMapping,

    #[error("missing required field `{0}`")]
    MissingField(&'static str),

    #[error("field `{0}` must not be empty")]
    EmptyField(&'static str),

    #[error("field `{field}` must be a {expected}")]
    InvalidFieldType {
        field: &'static str,
        expected: &'static str,
    },
}

/// Fatal errors returned by `PatchbayStore` operations.
#[derive(Debug, Error)]
pub enum StoreError {
    #[error("I/O error during {operation} at {path}: {source}")]
    Io {
        operation: &'static str,
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("invalid slug {slug:?}: {reason}")]
    InvalidSlug {
        slug: String,
        reason: &'static str,
    },

    #[error("invalid project scope path {path}: {reason}")]
    InvalidScope {
        path: PathBuf,
        reason: &'static str,
    },

    #[error("project scope collision for {project_id}: expected {expected}, found {found}")]
    ScopeCollision {
        project_id: String,
        expected: PathBuf,
        found: PathBuf,
    },

    #[error("invalid TOML config at {path}: {message}")]
    Config {
        path: PathBuf,
        message: String,
    },

    #[error("unsupported schema_version {found} in {path} (supported: {supported})")]
    UnsupportedSchema {
        path: PathBuf,
        found: u32,
        supported: u32,
    },

    #[error("{kind} `{slug}` not found")]
    NotFound {
        kind: ResourceKind,
        slug: Slug,
    },

    #[error("{kind} `{slug}` already exists")]
    AlreadyExists {
        kind: ResourceKind,
        slug: Slug,
    },

    #[error("invalid skill at {path}: {source}")]
    InvalidSkill {
        path: PathBuf,
        #[source]
        source: FrontmatterError,
    },

    #[error("invalid prompt at {path}: {source}")]
    InvalidPrompt {
        path: PathBuf,
        #[source]
        source: FrontmatterError,
    },

    #[error("unsafe path {path}: {reason}")]
    UnsafePath {
        path: PathBuf,
        reason: &'static str,
    },

    #[error("unexpected symlink encountered at {path}")]
    SymlinkEncountered {
        path: PathBuf,
    },

    #[error("prompt order value overflowed u32")]
    OrderOverflow,

    #[error("sync plan has {count} unresolved conflict(s) and cannot be applied")]
    SyncConflicts { count: usize },

    #[error("target `{path}` changed on disk since planning: {reason}")]
    SyncPreconditionFailed { path: PathBuf, reason: String },

    #[error("sync failed during {operation} at {path}: {message} (rollback: {rollback_status})")]
    SyncApplyFailed {
        operation: &'static str,
        path: PathBuf,
        message: String,
        rollback_status: String,
    },

    #[error("sync backup snapshot `{snapshot_id}` not found")]
    SyncBackupNotFound { snapshot_id: String },

    #[error("rollback blocked: {count} target(s) were modified after snapshot `{snapshot_id}` (pass force=true to override)")]
    RollbackDrift { snapshot_id: String, count: usize },
}

impl StoreError {
    pub(crate) fn io(operation: &'static str, path: impl Into<PathBuf>, source: std::io::Error) -> Self {
        Self::Io {
            operation,
            path: path.into(),
            source,
        }
    }
}

/// Classification of non-fatal issues surfaced in a `StoreSnapshot`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DiagnosticKind {
    ParseError,
    MissingSkillMd,
    NameMismatch,
    OrphanCatalogEntry,
    UnconfiguredResource,
    InvalidSlug,
    Symlink,
}

/// Non-fatal diagnostic reported during `PatchbayStore::snapshot` so a single broken
/// resource never prevents loading healthy resources.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoreDiagnostic {
    pub kind: ResourceKind,
    pub slug: Option<String>,
    pub path: PathBuf,
    pub problem: DiagnosticKind,
    pub message: String,
}

pub type Result<T> = std::result::Result<T, StoreError>;
