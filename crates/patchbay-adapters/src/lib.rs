//! Coding agent adapters, cross-agent discovery, non-destructive import, and target rendering.
//!
//! - [`adapters`]: `AgentAdapter` trait, `PromptTarget`, and built-in adapters (Antigravity, OpenCode, Kiro).
//! - [`fs_inspect`]: Symlink-safe path inspection, chain resolution, and ownership classification.
//! - [`discovery`]: Read-only cross-agent scanning and slug grouping (`discover_all`, `discover_all_for_store`).
//! - [`import`]: Non-destructive single-item and batch import into `PatchbayStore`.
//! - [`render`]: Desired target rendering and `plan_sync_for_store`.

pub mod adapters;
pub mod discovery;
pub mod fs_inspect;
pub mod import;
pub mod render;

// Adapters
pub use adapters::{
    ANTIGRAVITY_MAX_PROMPT_BYTES, AgentAdapter, AntigravityAdapter, KiroAdapter, OpenCodeAdapter,
    PromptTarget, builtin_adapters,
};

// Discovery
pub use discovery::{
    AgentDiscovery, DiscoveredPrompt, DiscoveredSkill, DiscoveryDiagnostic,
    DiscoveryDiagnosticKind, DiscoveryReport, DiscoverySource, GroupRelation, Importability,
    PromptGroup, SkillGroup, SkillPresence, discover_all, discover_all_for_store,
    discover_all_with_managed,
};

// Filesystem inspection
pub use fs_inspect::{
    EntryLinkKind, InspectedPath, ManagedTargetSet, Ownership, ResolvedTargetKind, inspect_path,
};

// Import
pub use import::{
    ImportConflictPolicy, ImportEnablement, ImportError, ImportOptions, ImportOutcome,
    ImportReport, ImportSkipReason, ImportedItem, SkippedItem, enable_agents_for_skill_entry,
    import_discovered, import_prompt, import_skill, is_skill_entry_eligible,
    pick_preferred_skill_entry,
};

// Target rendering & planning
pub use render::{
    MANAGED_PROMPT_FILE_PREFIX, RenderOutput, plan_sync_for_store, render_adapter_targets,
    render_all_targets, render_single_file_prompts,
};

// Convenience re-export from patchbay-core
pub use patchbay_core::normalize_slug;
