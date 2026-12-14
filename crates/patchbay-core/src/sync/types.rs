use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::model::{AgentId, ResourceKind, Scope};
use crate::slug::Slug;
use crate::sync::diff::TargetDiff;

/// Agent-agnostic desired state for a single target path on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DesiredTarget {
    pub agent: AgentId,
    pub resource_kind: ResourceKind,
    /// Resource slug (`None` for single-file aggregated prompts like `AGENTS.md` / `GEMINI.md`).
    pub slug: Option<Slug>,
    pub target_path: PathBuf,
    pub payload: DesiredPayload,
}

/// Desired filesystem payload for a [`DesiredTarget`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DesiredPayload {
    /// Regular file with exact desired bytes and precomputed BLAKE3 hex hash.
    File {
        bytes: Vec<u8>,
        content_hash: String,
    },
    /// Symlink pointing to a canonical skill directory in PatchBay's store.
    SkillSymlink {
        source_dir: PathBuf,
    },
    /// Copied skill directory tree mirroring `source_dir` with deterministic tree BLAKE3 hash.
    SkillDirCopy {
        source_dir: PathBuf,
        content_hash: String,
    },
}

impl DesiredPayload {
    pub fn file(bytes: Vec<u8>) -> Self {
        let content_hash = blake3::hash(&bytes).to_hex().to_string();
        Self::File {
            bytes,
            content_hash,
        }
    }
}

/// Observed state of a target path on disk at planning time (used for TOCTOU verification
/// before applying mutations).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum ObservedTargetState {
    Missing,
    File { content_hash: String },
    Symlink { link_target: PathBuf },
    Dir { content_hash: String },
    Other,
}

/// Kind of planned filesystem mutation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SyncOpKind {
    CreateFile {
        bytes: Vec<u8>,
        content_hash: String,
    },
    UpdateFile {
        bytes: Vec<u8>,
        old_hash: String,
        new_hash: String,
    },
    RemoveFile {
        old_hash: String,
    },
    CreateSymlink {
        link_target: PathBuf,
    },
    UpdateSymlink {
        old_target: PathBuf,
        new_target: PathBuf,
    },
    RemoveSymlink {
        old_target: PathBuf,
    },
    CreateDirCopy {
        source_dir: PathBuf,
        content_hash: String,
    },
    UpdateDirCopy {
        source_dir: PathBuf,
        old_hash: String,
        new_hash: String,
    },
    RemoveDirCopy {
        old_hash: String,
    },
    /// Replaces an existing entry of a different filesystem kind (e.g., switching a skill
    /// between `Symlink` and `Copy`, or adopting an unmanaged file/symlink/dir).
    ReplaceEntry {
        payload: DesiredPayload,
    },
}

/// Coarse classification of a [`SyncOpKind`] for summaries, counters, and UI styling.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SyncOpCategory {
    Create,
    Update,
    Remove,
}

/// Counts of planned operations broken down by [`SyncOpCategory`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SyncOpCounts {
    pub creates: usize,
    pub updates: usize,
    pub removals: usize,
}

impl SyncOpKind {
    pub fn category(&self) -> SyncOpCategory {
        match self {
            SyncOpKind::CreateFile { .. }
            | SyncOpKind::CreateSymlink { .. }
            | SyncOpKind::CreateDirCopy { .. } => SyncOpCategory::Create,
            SyncOpKind::UpdateFile { .. }
            | SyncOpKind::UpdateSymlink { .. }
            | SyncOpKind::UpdateDirCopy { .. }
            | SyncOpKind::ReplaceEntry { .. } => SyncOpCategory::Update,
            SyncOpKind::RemoveFile { .. }
            | SyncOpKind::RemoveSymlink { .. }
            | SyncOpKind::RemoveDirCopy { .. } => SyncOpCategory::Remove,
        }
    }
}

/// Why a [`SyncOp`] is mutating its target path (replaces mutually exclusive drift/adoption flags).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SyncOpOrigin {
    /// Standard managed create, update, strategy switch, or clean removal.
    #[default]
    Normal,
    /// Adopts a previously unmanaged file, directory, or symlink after explicit approval.
    AdoptUnmanaged,
    /// Overwrites, recreates, or prunes a managed target that drifted externally on disk.
    OverwriteDrift,
}

/// A single deterministic filesystem operation in a [`SyncPlan`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncOp {
    pub agent: AgentId,
    pub resource_kind: ResourceKind,
    pub slug: Option<Slug>,
    pub target_path: PathBuf,
    pub kind: SyncOpKind,
    /// Classification of whether this operation is normal, adopts an unmanaged target, or overrides drift.
    pub origin: SyncOpOrigin,
    /// Observed state on disk when the plan was computed (verified again at apply time).
    pub expected_before: ObservedTargetState,
    /// Human-readable preview diff for this operation.
    pub diff: TargetDiff,
}

impl SyncOp {
    pub fn category(&self) -> SyncOpCategory {
        self.kind.category()
    }

    pub fn is_removal(&self) -> bool {
        self.kind.category() == SyncOpCategory::Remove
    }

    pub fn is_drifted(&self) -> bool {
        self.origin == SyncOpOrigin::OverwriteDrift
    }

    pub fn adopts_unmanaged(&self) -> bool {
        self.origin == SyncOpOrigin::AdoptUnmanaged
    }
}

/// Classification of blocking conflicts detected during planning.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ConflictKind {
    /// An unmanaged file, directory, or symlink already exists at the target path.
    UnmanagedExists,
    /// A manifest-tracked target was modified externally on disk since the last sync.
    ManagedDrift,
    /// A target path has an unexpected filesystem entry type (e.g., FIFO/socket or non-empty conflict).
    UnexpectedEntryKind,
}

/// A blocking conflict that prevents `apply_sync_plan` from mutating disk until resolved or approved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncConflict {
    pub agent: AgentId,
    pub resource_kind: ResourceKind,
    pub slug: Option<Slug>,
    pub target_path: PathBuf,
    pub kind: ConflictKind,
    pub message: String,
    pub diff: Option<TargetDiff>,
}

/// Classification of non-fatal warnings surfaced during rendering or planning.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SyncWarningKind {
    AgentNotInstalled,
    SizeLimitExceeded,
    OpenCodeSharedShadow,
    NestedSymlinkInTarget,
    SymlinkedParentDir,
}

/// A non-fatal warning attached to a [`SyncPlan`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncWarning {
    pub agent: AgentId,
    pub kind: SyncWarningKind,
    pub path: PathBuf,
    pub message: String,
}

/// Options controlling how [`crate::sync::plan_sync`] handles unmanaged targets, drift, and agent scoping.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PlanOptions {
    /// Agents included in this sync plan. Empty means all agents (`AgentId::ALL`).
    pub agents: BTreeSet<AgentId>,
    /// Specific unmanaged target paths explicitly approved for adoption/overwrite.
    pub approved_unmanaged: BTreeSet<PathBuf>,
    /// If true, approve adopting all unmanaged collisions in this plan (e.g. CLI `--adopt`).
    pub adopt_all_unmanaged: bool,
    /// If true, allow overwriting or removing managed targets that drifted on disk (e.g. CLI `--force`).
    pub allow_drift: bool,
}

impl PlanOptions {
    pub fn includes_agent(&self, agent: AgentId) -> bool {
        self.agents.is_empty() || self.agents.contains(&agent)
    }

    pub fn approves_unmanaged(&self, path: &std::path::Path) -> bool {
        self.adopt_all_unmanaged || self.approved_unmanaged.contains(path)
    }
}

/// Complete deterministic sync plan computed without mutating disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncPlan {
    pub scope: Scope,
    pub agents: BTreeSet<AgentId>,
    pub ops: Vec<SyncOp>,
    pub conflicts: Vec<SyncConflict>,
    pub warnings: Vec<SyncWarning>,
    pub unchanged_count: usize,
}

impl SyncPlan {
    pub fn is_empty(&self) -> bool {
        self.ops.is_empty() && self.conflicts.is_empty()
    }

    pub fn has_conflicts(&self) -> bool {
        !self.conflicts.is_empty()
    }

    pub fn has_changes(&self) -> bool {
        !self.ops.is_empty()
    }

    pub fn op_counts(&self) -> SyncOpCounts {
        let mut counts = SyncOpCounts::default();
        for op in &self.ops {
            match op.category() {
                SyncOpCategory::Create => counts.creates += 1,
                SyncOpCategory::Update => counts.updates += 1,
                SyncOpCategory::Remove => counts.removals += 1,
            }
        }
        counts
    }
}

/// Outcome returned by [`crate::sync::apply_sync_plan`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApplyReport {
    pub scope: Scope,
    /// Snapshot ID created before applying mutations (`None` if plan had zero ops).
    pub backup_snapshot_id: Option<String>,
    pub applied_ops: usize,
    pub created: usize,
    pub updated: usize,
    pub removed: usize,
    pub manifest_entries: usize,
}

/// Summary metadata for a retained sync backup snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncBackupSummary {
    pub snapshot_id: String,
    pub created_at_unix_secs: u64,
    pub scope_id: String,
    pub reason: String,
    pub agents: BTreeSet<AgentId>,
    pub target_count: usize,
}

/// Options controlling [`crate::sync::rollback_sync`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RollbackOptions {
    /// If true, overwrite targets even if they were modified externally after the snapshot.
    pub force: bool,
    /// If true (default), capture a safety snapshot of the current state before rolling back.
    pub create_safety_snapshot: bool,
}

impl Default for RollbackOptions {
    fn default() -> Self {
        Self {
            force: false,
            create_safety_snapshot: true,
        }
    }
}

/// Outcome returned by [`crate::sync::rollback_sync`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RollbackReport {
    pub restored_snapshot_id: String,
    pub safety_snapshot_id: Option<String>,
    pub restored_targets: usize,
    pub removed_targets: usize,
    pub manifest_entries_restored: usize,
    pub drifted_targets: BTreeMap<PathBuf, String>,
}
