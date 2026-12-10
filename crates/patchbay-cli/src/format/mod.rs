mod discovery;
mod status;
mod sync;

pub use discovery::{write_discovery_report, write_import_report};
pub use status::write_status_report;
pub use sync::{
    write_apply_report, write_backup_list, write_conflicts, write_rollback_report,
    write_sync_plan, write_warnings,
};

pub(super) fn format_detected(installed: bool) -> &'static str {
    if installed { "detected" } else { "not found" }
}
