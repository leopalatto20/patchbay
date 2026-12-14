mod apply;
mod backup;
mod diff;
mod fs_ops;
mod manifest;
mod observe;
mod planner;
mod rollback;
mod types;

pub(crate) use apply::apply_sync_plan_with_retention;
pub use backup::DEFAULT_MAX_SYNC_BACKUPS;
pub(crate) use backup::list_sync_backups;
pub use diff::{DiffHunk, DiffLine, DiffLineKind, FileDiff, TargetDiff};
pub use manifest::{ManagedEntry, ManagedEntryKind, ManagedEntryState, SyncManifest};
pub(crate) use manifest::load_manifest;
pub use observe::hash_dir_tree;
pub use planner::plan_sync;
pub(crate) use rollback::rollback_sync_with_retention;
pub use types::{
    ApplyReport, ConflictKind, DesiredPayload, DesiredTarget, ObservedTargetState, PlanOptions,
    RollbackOptions, RollbackReport, SyncBackupSummary, SyncConflict, SyncOp, SyncOpCategory,
    SyncOpCounts, SyncOpKind, SyncOpOrigin, SyncPlan, SyncWarning, SyncWarningKind,
};
