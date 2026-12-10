//! Immutable, UI-ready snapshot types and builders.
//!
//! - [`mod`] (this file): pure UI snapshot data types (zero filesystem I/O).
//! - [`build`]: worker-side projection from `patchbay-core` / `patchbay-adapters` into [`AppSnapshot`].
//! - [`review`]: worker-side sync plan / diff projection into [`ReviewModel`].
//! - [`preview`]: UI-thread live prompt preview rendering from unsaved drafts.

mod build;
mod preview;
mod review;

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use patchbay_adapters::DiscoveryReport;
use patchbay_core::{
    AgentId, PathContext, ResourceKind, Slug, StoreSnapshot, SyncBackupSummary, SyncPlan,
    SyncStrategy,
};

pub use build::build_snapshot;
pub use preview::{render_live_kiro_files, render_live_single_file};

/// Stable index of an agent inside per-agent arrays (`[T; 3]`).
pub fn agent_index(agent: AgentId) -> usize {
    match agent {
        AgentId::Antigravity => 0,
        AgentId::OpenCode => 1,
        AgentId::Kiro => 2,
    }
}

/// Short label used on toggle pills and filters.
pub fn agent_short(agent: AgentId) -> &'static str {
    match agent {
        AgentId::Antigravity => "AG",
        AgentId::OpenCode => "OC",
        AgentId::Kiro => "Kiro",
    }
}

/// Per-agent enabled flags in `AgentId::ALL` order.
pub type AgentFlags = [bool; 3];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentStatus {
    pub agent: AgentId,
    pub installed: bool,
    pub enabled_skills: usize,
    pub strategy: SyncStrategy,
}

/// Sync state of one canonical resource for one agent target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetState {
    Synced,
    Off,
    PendingCreate,
    PendingUpdate,
    PendingRemove,
    Conflict,
    NotInstalled,
}

impl TargetState {
    pub fn label(self) -> &'static str {
        match self {
            TargetState::Synced => "synced",
            TargetState::Off => "off",
            TargetState::PendingCreate => "pending create",
            TargetState::PendingUpdate => "pending update",
            TargetState::PendingRemove => "pending remove",
            TargetState::Conflict => "conflict",
            TargetState::NotInstalled => "not installed",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillCard {
    pub slug: Slug,
    pub name: String,
    pub description: String,
    pub canonical_dir: String,
    pub supporting_files: Vec<String>,
    pub enabled: AgentFlags,
    pub dirty: AgentFlags,
    pub targets: [TargetState; 3],
    pub preview: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportCandidate {
    pub source_label: String,
    pub path: String,
    pub entry_path: PathBuf,
    pub hash: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnmanagedCard {
    pub slug: Slug,
    pub name: String,
    pub description: Option<String>,
    pub source_label: String,
    pub observed: Vec<AgentId>,
    pub path: String,
    pub link_kind: String,
    pub diverged: bool,
    /// True when at least one copy can be imported (manually for diverged groups).
    pub importable: bool,
    /// True when the single "Import" button can import this skill without a choice.
    pub one_click: bool,
    pub diagnostics: Vec<String>,
    pub candidates: Vec<ImportCandidate>,
    pub preview: Option<String>,
}

impl UnmanagedCard {
    pub fn has_issue(&self) -> bool {
        self.diverged || !self.importable || !self.diagnostics.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptCard {
    pub slug: Slug,
    pub title: String,
    pub position: usize,
    pub bytes: usize,
    pub body: String,
    pub raw_markdown: String,
    pub kiro_filename: String,
    pub kiro_rendered: String,
    pub enabled: AgentFlags,
    pub dirty: AgentFlags,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnmanagedSteeringFile {
    pub filename: String,
    pub path: String,
    pub bytes: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptTargets {
    pub antigravity_path: String,
    pub opencode_path: String,
    pub kiro_dir: String,
    pub kiro_unmanaged: Vec<UnmanagedSteeringFile>,
}

impl Default for PromptTargets {
    fn default() -> Self {
        Self {
            antigravity_path: "~/.gemini/config/GEMINI.md".to_owned(),
            opencode_path: "~/.config/opencode/AGENTS.md".to_owned(),
            kiro_dir: "~/.kiro/steering/".to_owned(),
            kiro_unmanaged: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpClass {
    Create,
    Update,
    Remove,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffKind {
    Hunk,
    Context,
    Add,
    Del,
    Meta,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffRow {
    pub kind: DiffKind,
    pub old_line: Option<usize>,
    pub new_line: Option<usize>,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiffPayload {
    File {
        additions: usize,
        deletions: usize,
        rows: Vec<DiffRow>,
    },
    Symlink {
        target: String,
        old_source: Option<String>,
        new_source: Option<String>,
    },
    DirCopy {
        target: String,
        added_files: Vec<String>,
        removed_files: Vec<String>,
        modified_files: Vec<String>,
        skill_md_additions: usize,
        skill_md_deletions: usize,
        skill_md_rows: Vec<DiffRow>,
    },
    Summary(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpRow {
    pub key: String,
    pub tag: &'static str,
    pub class: OpClass,
    pub agent: AgentId,
    pub resource_kind: ResourceKind,
    pub title: String,
    pub path: String,
    pub note: Option<&'static str>,
    pub additions: usize,
    pub deletions: usize,
    pub payload: DiffPayload,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConflictRow {
    pub key: String,
    pub agent: AgentId,
    pub resource_kind: ResourceKind,
    pub title: String,
    pub path: String,
    pub target_path: PathBuf,
    pub kind_label: &'static str,
    pub message: String,
    pub adoptable: bool,
    pub payload: Option<DiffPayload>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackupCard {
    pub snapshot_id: String,
    pub created_at_unix_secs: u64,
    pub reason: String,
    pub agents: Vec<AgentId>,
    pub target_count: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReviewModel {
    pub plan_id: u64,
    pub ops: Vec<OpRow>,
    pub conflicts: Vec<ConflictRow>,
    pub warnings: Vec<String>,
    pub creates: usize,
    pub updates: usize,
    pub removes: usize,
    pub unchanged: usize,
}

impl ReviewModel {
    /// Pending entries shown on the sidebar badge and CTA buttons.
    pub fn pending(&self) -> usize {
        self.ops.len() + self.conflicts.len()
    }
}

/// Live preview of one Kiro steering file (`patchbay-<slug>.md`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KiroPreviewFile {
    pub slug: Slug,
    pub title: String,
    pub filename: String,
    pub rendered: String,
    pub bytes: usize,
    pub dirty: bool,
}

/// Everything the UI renders, produced off the UI thread.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AppSnapshot {
    pub loaded: bool,
    pub store_path: String,
    pub agents: Vec<AgentStatus>,
    pub skills: Vec<SkillCard>,
    pub unmanaged: Vec<UnmanagedCard>,
    pub prompts: Vec<PromptCard>,
    pub prompt_targets: PromptTargets,
    pub gemini_bytes: usize,
    pub gemini_cap: usize,
    pub review: ReviewModel,
    pub backups: Vec<BackupCard>,
    pub latest_backup: Option<String>,
}

impl AppSnapshot {
    pub fn agent(&self, agent: AgentId) -> Option<&AgentStatus> {
        self.agents.iter().find(|a| a.agent == agent)
    }

    pub fn one_click_imports(&self) -> usize {
        self.unmanaged.iter().filter(|u| u.one_click).count()
    }
}

/// Last-synced enablement of single-file prompt targets (Antigravity, OpenCode), recorded by the
/// worker whenever that agent's rendered file has no pending change. Used for dirty pips, since
/// a single aggregated file can't attribute a pending op to one prompt module.
pub type PromptBaseline = BTreeMap<AgentId, BTreeSet<Slug>>;

/// Inputs gathered by the worker for one snapshot.
pub struct BuildInput<'a> {
    pub ctx: &'a PathContext,
    pub store: &'a StoreSnapshot,
    pub report: &'a DiscoveryReport,
    pub plan: &'a SyncPlan,
    pub plan_id: u64,
    pub backups: &'a [SyncBackupSummary],
}
