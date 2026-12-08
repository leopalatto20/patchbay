pub mod apply;
pub mod backup;
pub mod diff;
pub mod manifest;
pub mod planner;
pub mod types;

pub use apply::{
    apply_sync_plan, apply_sync_plan_with_retention, rollback_sync, rollback_sync_with_retention,
};
pub use backup::{DEFAULT_MAX_SYNC_BACKUPS, list_sync_backups};
pub use diff::{DiffHunk, DiffLine, DiffLineKind, FileDiff, TargetDiff, compute_dir_diff, compute_file_diff};
pub use manifest::{ManagedEntry, ManagedEntryKind, SyncManifest, load_manifest};
pub use planner::{hash_dir_tree, plan_sync};
pub use types::{
    ApplyReport, ConflictKind, DesiredPayload, DesiredTarget, ObservedTargetState, PlanOptions,
    RollbackOptions, RollbackReport, SyncBackupSummary, SyncConflict, SyncOp, SyncOpKind, SyncPlan,
    SyncWarning, SyncWarningKind,
};
