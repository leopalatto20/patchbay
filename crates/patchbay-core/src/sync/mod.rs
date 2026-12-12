pub mod apply;
pub mod backup;
pub mod diff;
mod fs_ops;
pub mod manifest;
pub mod observe;
pub mod planner;
pub mod rollback;
pub mod types;

pub use apply::{apply_sync_plan, apply_sync_plan_with_retention};
pub use backup::{DEFAULT_MAX_SYNC_BACKUPS, list_sync_backups};
pub use diff::{
    DiffHunk, DiffLine, DiffLineKind, FileDiff, TargetDiff, compute_dir_diff, compute_file_diff,
};
pub use manifest::{
    ManagedEntry, ManagedEntryKind, ManagedEntryState, SyncManifest, load_manifest,
};
pub use observe::hash_dir_tree;
pub use planner::plan_sync;
pub use rollback::{rollback_sync, rollback_sync_with_retention};
pub use types::{
    ApplyReport, ConflictKind, DesiredPayload, DesiredTarget, ObservedTargetState, PlanOptions,
    RollbackOptions, RollbackReport, SyncBackupSummary, SyncConflict, SyncOp, SyncOpKind,
    SyncOpOrigin, SyncPlan, SyncWarning, SyncWarningKind,
};
