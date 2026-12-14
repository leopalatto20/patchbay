//! Coding agent adapters, cross-agent discovery, non-destructive import, and target rendering.
//!
//! All public types and workflows are exported flat at the crate root; per-agent filesystem
//! details stay encapsulated behind [`AgentAdapter`] and high-level entrypoints
//! ([`inspect_workspace`], [`discover_all_for_store`], [`plan_sync_for_store`], [`import_discovered`]).

mod adapters;
mod discovery;
mod fs_inspect;
mod import;
mod render;

// Adapters
pub use adapters::{ANTIGRAVITY_MAX_PROMPT_BYTES, AgentAdapter, PromptTarget, builtin_adapters};

// Discovery
pub use discovery::{
    AgentDiscovery, DiscoveredPrompt, DiscoveredSkill, DiscoveryDiagnostic,
    DiscoveryDiagnosticKind, DiscoveryReport, DiscoverySource, GroupRelation, Importability,
    PromptGroup, SkillGroup, SkillPresence, discover_all, discover_all_for_store,
    discover_all_with_managed,
};

// Ownership & managed target sets
pub use fs_inspect::{EntryLinkKind, ManagedTargetSet, Ownership};

// Import
pub use import::{
    ImportConflictPolicy, ImportEnablement, ImportError, ImportOptions, ImportOutcome,
    ImportReport, ImportSkipReason, ImportedItem, SkippedItem, import_discovered, import_prompt,
    import_skill, import_skill_candidate, import_skill_groups,
};

// Workspace inspection, target rendering & sync planning
pub use render::{
    MANAGED_PROMPT_FILE_PREFIX, WorkspaceSnapshot, inspect_workspace, plan_sync_for_store,
    render_single_file_prompts,
};

// Convenience re-export from patchbay-core
pub use patchbay_core::normalize_slug;
