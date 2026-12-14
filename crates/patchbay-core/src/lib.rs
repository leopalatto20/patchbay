//! Canonical domain model, local store, and atomic sync engine for PatchBay.
//!
//! All public types and entrypoints are exported flat at the crate root; internal storage,
//! locking, and filesystem plumbing stay encapsulated behind [`PatchbayStore`] and [`plan_sync`].

mod error;
mod frontmatter;
mod model;
mod paths;
mod prompt;
mod skill;
mod slug;
mod store;
mod sync;
mod toml_util;

// Domain types & errors
pub use error::{DiagnosticKind, FrontmatterError, Result, StoreDiagnostic, StoreError};
pub use model::{
    AgentId, AgentSettings, OnConflict, ResourceKind, Scope, StoreSettings, StoreSnapshot,
    SyncStrategy,
};
pub use paths::{PathContext, ScopeLayout, StoreLayout, normalize_project_path};
pub use slug::{MAX_SLUG_LEN, Slug, normalize_slug};

// Markdown & frontmatter parsers
pub use frontmatter::{SplitFrontmatter, split_frontmatter};
pub use prompt::{
    PromptFrontmatter, PromptModule, format_prompt_markdown, normalize_markdown_newlines,
    parse_prompt_md, render_prompt_with_passthrough_frontmatter,
};
pub use skill::{Skill, SkillFrontmatter, SkillMeta, parse_skill_md};

// Canonical store (owns CRUD, snapshots, manifest, atomic sync apply, backups, and rollback)
pub use store::PatchbayStore;
pub use store::backup::DEFAULT_MAX_BACKUPS_PER_RESOURCE;

// Sync planning & report types
pub use sync::{
    ApplyReport, ConflictKind, DEFAULT_MAX_SYNC_BACKUPS, DesiredPayload, DesiredTarget, DiffHunk,
    DiffLine, DiffLineKind, FileDiff, ManagedEntry, ManagedEntryKind, ManagedEntryState,
    ObservedTargetState, PlanOptions, RollbackOptions, RollbackReport, SyncBackupSummary,
    SyncConflict, SyncManifest, SyncOp, SyncOpCategory, SyncOpCounts, SyncOpKind, SyncOpOrigin,
    SyncPlan, SyncWarning, SyncWarningKind, TargetDiff, hash_dir_tree, plan_sync,
};
