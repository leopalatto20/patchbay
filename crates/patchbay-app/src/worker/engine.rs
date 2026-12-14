use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use patchbay_adapters::{
    DiscoveryReport, ImportError, ImportOptions, ImportOutcome, ImportSkipReason,
    discover_all_for_store, import_skill_candidate, import_skill_groups, inspect_workspace,
    plan_sync_for_store,
};
use patchbay_core::{
    ConflictKind, PatchbayStore, PathContext, PlanOptions, RollbackOptions, Scope, Slug,
    StoreError, SyncPlan,
};

use crate::snapshot::{AppSnapshot, PromptBaselines, build_snapshot};
use crate::worker::{Command, Notice};

/// Explicit staging state machine for the worker's discovery report, unmanaged approvals,
/// and optimistic-concurrency sync plan.
enum SyncStagingState {
    /// Before the first discovery + plan refresh has completed.
    Unscanned { approved: BTreeSet<PathBuf> },
    /// Latest plan has zero ops and zero blocking conflicts.
    Clean { report: DiscoveryReport },
    /// Latest plan has blocking conflicts; user can stage unmanaged path approvals.
    Blocked {
        report: DiscoveryReport,
        approved: BTreeSet<PathBuf>,
    },
    /// Latest plan has pending ops and zero conflicts; ready for `ApplySync`.
    Ready {
        plan_id: u64,
        report: DiscoveryReport,
        plan: SyncPlan,
        approved: BTreeSet<PathBuf>,
    },
}

impl SyncStagingState {
    fn approved(&self) -> BTreeSet<PathBuf> {
        match self {
            SyncStagingState::Unscanned { approved }
            | SyncStagingState::Blocked { approved, .. }
            | SyncStagingState::Ready { approved, .. } => approved.clone(),
            SyncStagingState::Clean { .. } => BTreeSet::new(),
        }
    }

    fn report(&self) -> Option<&DiscoveryReport> {
        match self {
            SyncStagingState::Unscanned { .. } => None,
            SyncStagingState::Clean { report, .. }
            | SyncStagingState::Blocked { report, .. }
            | SyncStagingState::Ready { report, .. } => Some(report),
        }
    }

    fn clear_approvals(&mut self) {
        match self {
            SyncStagingState::Unscanned { approved }
            | SyncStagingState::Blocked { approved, .. }
            | SyncStagingState::Ready { approved, .. } => approved.clear(),
            SyncStagingState::Clean { .. } => {}
        }
    }

    fn approve_unmanaged(&mut self, path: PathBuf) {
        match self {
            SyncStagingState::Unscanned { approved }
            | SyncStagingState::Blocked { approved, .. }
            | SyncStagingState::Ready { approved, .. } => {
                approved.insert(path);
            }
            SyncStagingState::Clean { .. } => {
                *self = SyncStagingState::Unscanned {
                    approved: BTreeSet::from([path]),
                };
            }
        }
    }

    fn transition(
        plan_id: u64,
        report: DiscoveryReport,
        plan: SyncPlan,
        mut approved: BTreeSet<PathBuf>,
    ) -> Self {
        // Prune approvals that no longer correspond to an adoption op or unmanaged conflict.
        approved.retain(|path| {
            plan.ops
                .iter()
                .any(|op| op.adopts_unmanaged() && &op.target_path == path)
                || plan
                    .conflicts
                    .iter()
                    .any(|c| c.kind == ConflictKind::UnmanagedExists && &c.target_path == path)
        });
        if plan.has_conflicts() {
            SyncStagingState::Blocked { report, approved }
        } else if plan.has_changes() {
            SyncStagingState::Ready {
                plan_id,
                report,
                plan,
                approved,
            }
        } else {
            SyncStagingState::Clean { report }
        }
    }
}

/// Worker-thread state. Never touches Rune.
pub(super) struct Engine {
    ctx: PathContext,
    store: PatchbayStore,
    scope: Scope,
    snapshot: Arc<AppSnapshot>,
    baselines: PromptBaselines,
    staging: SyncStagingState,
    next_plan_id: u64,
}

impl Engine {
    pub(super) fn new(ctx: PathContext) -> Self {
        let store = PatchbayStore::new(&ctx);
        Self {
            ctx,
            store,
            scope: Scope::Global,
            snapshot: Arc::new(AppSnapshot::default()),
            baselines: PromptBaselines::new(),
            staging: SyncStagingState::Unscanned {
                approved: BTreeSet::new(),
            },
            next_plan_id: 0,
        }
    }

    pub(super) fn snapshot(&self) -> Arc<AppSnapshot> {
        self.snapshot.clone()
    }

    fn plan_options(&self) -> PlanOptions {
        PlanOptions {
            approved_unmanaged: self.staging.approved(),
            ..PlanOptions::default()
        }
    }

    fn import_options(&self) -> ImportOptions {
        ImportOptions {
            scope: self.scope.clone(),
            ..ImportOptions::default()
        }
    }

    /// Runs one command, then refreshes the snapshot. Returns a user-facing notice.
    pub(super) fn run(&mut self, command: Command) -> Option<Notice> {
        let result = self.execute(command);
        let refreshed = self.refresh();
        match (result, refreshed) {
            (Err(err), _) => Some(Notice::Error(err)),
            (Ok(_), Err(err)) => Some(Notice::Error(err)),
            (Ok(msg), Ok(())) => msg.map(Notice::Info),
        }
    }

    fn execute(&mut self, command: Command) -> Result<Option<String>, String> {
        match command {
            Command::Rescan => {
                self.staging.clear_approvals();
                Ok(None)
            }
            Command::SetSkillEnabled {
                slug,
                agent,
                enabled,
            } => self
                .store
                .set_skill_enabled(&self.scope, &slug, agent, enabled)
                .map(|_| None)
                .map_err(|e| format!("Toggle failed: {e}")),
            Command::SetPromptEnabled {
                slug,
                agent,
                enabled,
            } => self
                .store
                .set_prompt_enabled(&self.scope, &slug, agent, enabled)
                .map(|_| None)
                .map_err(|e| format!("Toggle failed: {e}")),
            Command::SavePrompt { slug, markdown } => self
                .store
                .save_prompt(&self.scope, &slug, &markdown)
                .map(|saved| Some(format!("Saved {}", saved.slug)))
                .map_err(|e| format!("Save failed: {e}")),
            Command::DeletePrompt { slug } => self
                .store
                .delete_prompt(&self.scope, &slug)
                .map(|_| Some(format!("Deleted {slug}")))
                .map_err(|e| format!("Delete failed: {e}")),
            Command::ReorderPrompts { ordered } => self
                .store
                .reorder_prompts(&self.scope, &ordered)
                .map(|_| None)
                .map_err(|e| format!("Reorder failed: {e}")),
            Command::ImportSkill { slug } => self.import_groups(&BTreeSet::from([slug])),
            Command::ImportAllSafe => {
                let slugs: BTreeSet<Slug> = self
                    .snapshot
                    .unmanaged
                    .iter()
                    .filter(|u| u.is_one_click())
                    .map(|u| u.slug.clone())
                    .collect();
                if slugs.is_empty() {
                    return Ok(Some("Nothing to import".to_owned()));
                }
                self.import_groups(&slugs)
            }
            Command::ImportCandidate { slug, entry_path } => {
                self.import_candidate(&slug, &entry_path)
            }
            Command::ApproveUnmanaged { path } => {
                self.staging.approve_unmanaged(path);
                Ok(None)
            }
            Command::ApplySync { expected_plan_id } => self.apply(expected_plan_id),
            Command::RollbackLast => self.rollback(None),
            Command::RollbackSnapshot { snapshot_id } => self.rollback(Some(&snapshot_id)),
        }
    }

    fn current_report(&self) -> Result<DiscoveryReport, String> {
        match self.staging.report() {
            Some(report) => Ok(report.clone()),
            None => discover_all_for_store(&self.store, &self.ctx, &self.scope)
                .map_err(|e| format!("Discovery failed: {e}")),
        }
    }

    fn import_groups(&mut self, slugs: &BTreeSet<Slug>) -> Result<Option<String>, String> {
        let report = self.current_report()?;
        let result = import_skill_groups(&self.store, &report, slugs, &self.import_options())
            .map_err(format_import_error)?;
        if result.imported.is_empty() {
            let reason = result
                .skipped
                .first()
                .map(|s| skip_reason(&s.reason))
                .unwrap_or_else(|| "nothing imported".to_owned());
            return Err(format!("Import skipped: {reason}"));
        }
        Ok(Some(match result.imported.as_slice() {
            [one] => format!("Imported {}", one.slug),
            many => format!("Imported {} skills", many.len()),
        }))
    }

    fn import_candidate(
        &mut self,
        slug: &Slug,
        entry_path: &Path,
    ) -> Result<Option<String>, String> {
        let report = self.current_report()?;
        match import_skill_candidate(
            &self.store,
            &report,
            slug,
            entry_path,
            &self.import_options(),
        ) {
            Ok(ImportOutcome::Imported(item)) => Ok(Some(format!("Imported {}", item.slug))),
            Ok(ImportOutcome::Skipped(item)) => {
                Err(format!("Import skipped: {}", skip_reason(&item.reason)))
            }
            Err(err) => Err(format_import_error(err)),
        }
    }

    fn apply(&mut self, expected_plan_id: u64) -> Result<Option<String>, String> {
        let plan = plan_sync_for_store(&self.store, &self.ctx, &self.scope, &self.plan_options())
            .map_err(|e| format!("Planning failed: {e}"))?;
        if plan.has_conflicts() {
            return Err(format!(
                "{} conflict(s) block sync; nothing was changed",
                plan.conflicts.len()
            ));
        }
        if !plan.has_changes() {
            return Ok(Some("Already in sync".to_owned()));
        }
        match &self.staging {
            SyncStagingState::Ready {
                plan_id,
                plan: staged_plan,
                ..
            } if *plan_id == expected_plan_id && staged_plan == &plan => {}
            _ => return Err("Plan changed; review again".to_owned()),
        }
        let report = self
            .store
            .apply_sync_plan(&plan)
            .map_err(|e| format!("Sync failed: {e}"))?;
        self.staging.clear_approvals();
        Ok(Some(match report.backup_snapshot_id {
            Some(id) => format!("Applied {} change(s) · backup {id}", report.applied_ops),
            None => format!("Applied {} change(s)", report.applied_ops),
        }))
    }

    fn rollback(&mut self, snapshot_id: Option<&str>) -> Result<Option<String>, String> {
        match self
            .store
            .rollback_sync(&self.scope, snapshot_id, &RollbackOptions::default())
        {
            Ok(report) => Ok(Some(format!(
                "Rolled back {} ({} restored, {} removed)",
                report.restored_snapshot_id, report.restored_targets, report.removed_targets
            ))),
            Err(StoreError::NoSyncBackups) => Err("No sync backup to roll back".to_owned()),
            Err(StoreError::RollbackDrift { count, .. }) => Err(format!(
                "Rollback blocked: {count} target(s) changed since the backup"
            )),
            Err(e) => Err(format!("Rollback failed: {e}")),
        }
    }

    /// Re-reads the store, rediscovers agents, and recomputes the sync plan.
    fn refresh(&mut self) -> Result<(), String> {
        let approved = self.staging.approved();
        let workspace = inspect_workspace(
            &self.store,
            &self.ctx,
            &self.scope,
            &PlanOptions {
                approved_unmanaged: approved.clone(),
                ..PlanOptions::default()
            },
        )
        .map_err(|e| format!("Refresh failed: {e}"))?;

        self.next_plan_id = self.next_plan_id.wrapping_add(1);
        let plan_id = self.next_plan_id;
        let built = build_snapshot(&self.ctx, &workspace, plan_id, &mut self.baselines);
        self.staging =
            SyncStagingState::transition(plan_id, workspace.discovery, workspace.plan, approved);
        self.snapshot = Arc::new(built);
        Ok(())
    }
}

fn format_import_error(err: ImportError) -> String {
    match err {
        ImportError::NotFound { .. } => "Skill no longer found; rescan".to_owned(),
        ImportError::NotImportable { reason, .. } => reason,
        other => format!("Import failed: {other}"),
    }
}

fn skip_reason(reason: &ImportSkipReason) -> String {
    match reason {
        ImportSkipReason::AlreadyInStore => "already in store".to_owned(),
        ImportSkipReason::AlreadyManaged => "already managed".to_owned(),
        ImportSkipReason::DivergedConflict { .. } => "diverged copies; choose one".to_owned(),
        ImportSkipReason::ExternalSymlink => "external symlink".to_owned(),
        ImportSkipReason::NotImportable { reason } => reason.clone(),
    }
}
