//! Background worker: owns every filesystem operation (discovery, store mutations, planning,
//! sync, rollback) and sends immutable [`AppSnapshot`]s back to the UI thread.
//!
//! Commands run strictly in send order on one service thread (`rune::task::serve`). After
//! queueing an event the worker calls the Rune [`Waker`] so the app's `poll` drains it on the
//! next frame; nothing here runs inside a frame.

use std::collections::BTreeSet;
use std::ops::ControlFlow;
use std::panic::{self, AssertUnwindSafe};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::{Arc, Mutex};

use patchbay_adapters::{
    DiscoveryReport, ImportOptions, ImportOutcome, ImportSkipReason, discover_all_for_store,
    enable_agents_for_skill_entry, import_discovered, import_skill, is_skill_entry_eligible,
    plan_sync_for_store,
};
use patchbay_core::{
    AgentId, ConflictKind, PatchbayStore, PathContext, PlanOptions, RollbackOptions, Scope, Slug,
    StoreError, SyncPlan,
};
use rune::Waker;

use crate::snapshot::{AppSnapshot, BuildInput, PromptBaseline, build_snapshot};

/// What the worker is currently doing (shown in the status chrome).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Activity {
    #[default]
    Idle,
    Scanning,
    Updating,
    Importing,
    Applying,
    RollingBack,
}

impl Activity {
    pub fn label(self) -> &'static str {
        match self {
            Activity::Idle => "Idle",
            Activity::Scanning => "Scanning…",
            Activity::Updating => "Updating…",
            Activity::Importing => "Importing…",
            Activity::Applying => "Applying…",
            Activity::RollingBack => "Rolling back…",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    Rescan,
    SetSkillEnabled {
        slug: Slug,
        agent: AgentId,
        enabled: bool,
    },
    SetPromptEnabled {
        slug: Slug,
        agent: AgentId,
        enabled: bool,
    },
    /// Creates or updates a canonical prompt module (`prompts/<slug>.md`).
    SavePrompt {
        slug: Slug,
        markdown: String,
    },
    /// Deletes a canonical prompt module after backing it up.
    DeletePrompt {
        slug: Slug,
    },
    /// Reorders canonical prompt modules according to `ordered` (`10, 20, 30, ...`).
    ReorderPrompts {
        ordered: Vec<Slug>,
    },
    /// Imports one unmanaged skill group using the default enablement rules.
    ImportSkill {
        slug: Slug,
    },
    /// Imports one specific copy of a diverged skill.
    ImportCandidate {
        slug: Slug,
        entry_path: PathBuf,
    },
    /// Imports every unmanaged skill that needs no user choice.
    ImportAllSafe,
    /// Approves replacing one unmanaged target path in the next plan (shown as a conflict).
    ApproveUnmanaged {
        path: PathBuf,
    },
    /// Applies the sync plan previously previewed as `expected_plan_id`.
    ApplySync {
        expected_plan_id: u64,
    },
    RollbackLast,
    /// Rolls back a specific retained sync backup snapshot by ID.
    RollbackSnapshot {
        snapshot_id: String,
    },
}

impl Command {
    pub fn activity(&self) -> Activity {
        match self {
            Command::Rescan => Activity::Scanning,
            Command::SetSkillEnabled { .. }
            | Command::SetPromptEnabled { .. }
            | Command::SavePrompt { .. }
            | Command::DeletePrompt { .. }
            | Command::ReorderPrompts { .. }
            | Command::ApproveUnmanaged { .. } => Activity::Updating,
            Command::ImportSkill { .. }
            | Command::ImportCandidate { .. }
            | Command::ImportAllSafe => Activity::Importing,
            Command::ApplySync { .. } => Activity::Applying,
            Command::RollbackLast | Command::RollbackSnapshot { .. } => Activity::RollingBack,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Notice {
    Info(String),
    Error(String),
}

#[derive(Debug, Clone)]
pub enum WorkerEvent {
    Started {
        activity: Activity,
    },
    Finished {
        seq: u64,
        snapshot: Arc<AppSnapshot>,
        notice: Option<Notice>,
    },
}

struct Envelope {
    seq: u64,
    command: Command,
}

type WakerSlot = Arc<Mutex<Option<Waker>>>;

/// UI-side handle to the worker thread.
pub struct Worker {
    commands: Sender<Envelope>,
    events: Receiver<WorkerEvent>,
    waker: WakerSlot,
    next_seq: u64,
}

impl Worker {
    /// Starts the worker thread for `ctx`. No I/O happens until a command arrives.
    pub fn spawn(ctx: PathContext) -> std::io::Result<Self> {
        let (commands, command_rx) = mpsc::channel::<Envelope>();
        let (event_tx, events) = mpsc::channel::<WorkerEvent>();
        let waker: WakerSlot = Arc::new(Mutex::new(None));

        let mut engine = Engine::new(ctx);
        let wake_slot = waker.clone();
        let emit = move |event: WorkerEvent| -> bool {
            let sent = event_tx.send(event).is_ok();
            let wake = wake_slot.lock().ok().and_then(|w| w.clone());
            if let Some(wake) = wake {
                wake();
            }
            sent
        };

        rune::task::serve("patchbay-worker", command_rx, move |env: Envelope| {
            let started = emit(WorkerEvent::Started {
                activity: env.command.activity(),
            });
            if !started {
                return ControlFlow::Break(());
            }
            let (notice, snapshot) = match panic::catch_unwind(AssertUnwindSafe(|| {
                let notice = engine.run(env.command);
                (notice, engine.snapshot())
            })) {
                Ok(outcome) => outcome,
                Err(payload) => {
                    let msg = payload
                        .downcast_ref::<&str>()
                        .copied()
                        .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
                        .unwrap_or("unexpected panic");
                    (
                        Some(Notice::Error(format!("Worker error: {msg}"))),
                        engine.snapshot(),
                    )
                }
            };
            if emit(WorkerEvent::Finished {
                seq: env.seq,
                snapshot,
                notice,
            }) {
                ControlFlow::Continue(())
            } else {
                ControlFlow::Break(())
            }
        })?;

        Ok(Self {
            commands,
            events,
            waker,
            next_seq: 1,
        })
    }

    /// Installs the Rune waker so finished work schedules a frame.
    pub fn set_waker(&self, waker: Waker) {
        if let Ok(mut slot) = self.waker.lock() {
            *slot = Some(waker);
        }
    }

    /// Queues `command` and returns its sequence number (or `None` if the worker stopped).
    pub fn send(&mut self, command: Command) -> Option<u64> {
        let seq = self.next_seq;
        self.next_seq += 1;
        self.commands
            .send(Envelope { seq, command })
            .ok()
            .map(|_| seq)
    }

    pub fn try_recv(&self) -> Result<WorkerEvent, TryRecvError> {
        self.events.try_recv()
    }

    #[cfg(test)]
    pub fn disconnected_for_test() -> Self {
        let (commands, _command_rx) = mpsc::channel();
        let (_event_tx, events) = mpsc::channel();
        Self {
            commands,
            events,
            waker: Arc::new(Mutex::new(None)),
            next_seq: 1,
        }
    }

    #[cfg(test)]
    pub fn recv_timeout(&self, timeout: std::time::Duration) -> Option<WorkerEvent> {
        self.events.recv_timeout(timeout).ok()
    }
}

/// Worker-thread state. Never touches Rune.
struct Engine {
    ctx: PathContext,
    store: PatchbayStore,
    scope: Scope,
    report: Option<DiscoveryReport>,
    snapshot: Arc<AppSnapshot>,
    baseline: PromptBaseline,
    approved: BTreeSet<PathBuf>,
    last_plan: Option<SyncPlan>,
    plan_id: u64,
}

impl Engine {
    fn new(ctx: PathContext) -> Self {
        let store = PatchbayStore::new(&ctx);
        Self {
            ctx,
            store,
            scope: Scope::Global,
            report: None,
            snapshot: Arc::new(AppSnapshot::default()),
            baseline: PromptBaseline::new(),
            approved: BTreeSet::new(),
            last_plan: None,
            plan_id: 0,
        }
    }

    fn snapshot(&self) -> Arc<AppSnapshot> {
        self.snapshot.clone()
    }

    fn plan_options(&self) -> PlanOptions {
        PlanOptions {
            approved_unmanaged: self.approved.clone(),
            ..PlanOptions::default()
        }
    }

    /// Runs one command, then refreshes the snapshot. Returns a user-facing notice.
    fn run(&mut self, command: Command) -> Option<Notice> {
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
                self.approved.clear();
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
                    .filter(|u| u.one_click)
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
                self.approved.insert(path);
                Ok(None)
            }
            Command::ApplySync { expected_plan_id } => self.apply(expected_plan_id),
            Command::RollbackLast => self.rollback(None),
            Command::RollbackSnapshot { snapshot_id } => self.rollback(Some(&snapshot_id)),
        }
    }

    fn ensure_report(&mut self) -> Result<&DiscoveryReport, String> {
        if self.report.is_none() {
            let report = discover_all_for_store(&self.store, &self.ctx, &self.scope)
                .map_err(|e| format!("Discovery failed: {e}"))?;
            self.report = Some(report);
        }
        Ok(self.report.as_ref().expect("report set above"))
    }

    fn import_groups(&mut self, slugs: &BTreeSet<Slug>) -> Result<Option<String>, String> {
        let report = self.ensure_report()?;
        let subset = DiscoveryReport {
            shared_skills_dir: report.shared_skills_dir.clone(),
            shared_skills: Vec::new(),
            agents: Vec::new(),
            skill_groups: report
                .skill_groups
                .iter()
                .filter(|g| slugs.contains(&g.slug))
                .cloned()
                .collect(),
            prompt_groups: Vec::new(),
            diagnostics: Vec::new(),
        };
        if subset.skill_groups.is_empty() {
            return Err("Skill no longer found; rescan".to_owned());
        }
        let options = ImportOptions {
            scope: self.scope.clone(),
            ..ImportOptions::default()
        };
        let result = import_discovered(&self.store, &subset, &options)
            .map_err(|e| format!("Import failed: {e}"))?;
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
        entry_path: &std::path::Path,
    ) -> Result<Option<String>, String> {
        let report = self.ensure_report()?;
        let group = report
            .skill_groups
            .iter()
            .find(|g| &g.slug == slug)
            .ok_or_else(|| "Skill no longer found; rescan".to_owned())?;
        let entry = group
            .entries
            .iter()
            .find(|e| e.path == entry_path && is_skill_entry_eligible(e, false))
            .ok_or_else(|| "Selected copy is not importable".to_owned())?
            .clone();
        // Enable only the agents that hold this exact copy explicitly.
        let enable_for = enable_agents_for_skill_entry(group, &entry, false, true);
        let options = ImportOptions {
            scope: self.scope.clone(),
            ..ImportOptions::default()
        };
        match import_skill(
            &self.store,
            &entry,
            Some(slug.clone()),
            &enable_for,
            &options,
        ) {
            Ok(ImportOutcome::Imported(item)) => Ok(Some(format!("Imported {}", item.slug))),
            Ok(ImportOutcome::Skipped(item)) => {
                Err(format!("Import skipped: {}", skip_reason(&item.reason)))
            }
            Err(e) => Err(format!("Import failed: {e}")),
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
        if expected_plan_id != self.plan_id || self.last_plan.as_ref() != Some(&plan) {
            return Err("Plan changed; review again".to_owned());
        }
        let report = self
            .store
            .apply_sync_plan(&plan)
            .map_err(|e| format!("Sync failed: {e}"))?;
        self.approved.clear();
        Ok(Some(match report.backup_snapshot_id {
            Some(id) => format!("Applied {} change(s) · backup {id}", report.applied_ops),
            None => format!("Applied {} change(s)", report.applied_ops),
        }))
    }

    fn rollback(&mut self, snapshot_id: Option<&str>) -> Result<Option<String>, String> {
        let target_id = match snapshot_id {
            Some(id) => id.to_owned(),
            None => {
                let backups = self
                    .store
                    .list_sync_backups(&self.scope)
                    .map_err(|e| format!("Rollback failed: {e}"))?;
                backups
                    .first()
                    .ok_or_else(|| "No sync backup to roll back".to_owned())?
                    .snapshot_id
                    .clone()
            }
        };
        match self
            .store
            .rollback_sync(&self.scope, &target_id, &RollbackOptions::default())
        {
            Ok(report) => Ok(Some(format!(
                "Rolled back {} ({} restored, {} removed)",
                report.restored_snapshot_id, report.restored_targets, report.removed_targets
            ))),
            Err(StoreError::RollbackDrift { count, .. }) => Err(format!(
                "Rollback blocked: {count} target(s) changed since the backup"
            )),
            Err(e) => Err(format!("Rollback failed: {e}")),
        }
    }

    /// Re-reads the store, rediscovers agents, and recomputes the sync plan.
    fn refresh(&mut self) -> Result<(), String> {
        let store_snapshot = self
            .store
            .snapshot(&self.scope)
            .map_err(|e| format!("Failed to read store: {e}"))?;
        let report = discover_all_for_store(&self.store, &self.ctx, &self.scope)
            .map_err(|e| format!("Discovery failed: {e}"))?;
        let plan = plan_sync_for_store(&self.store, &self.ctx, &self.scope, &self.plan_options())
            .map_err(|e| format!("Planning failed: {e}"))?;
        // Prune approvals that no longer correspond to an adoption op or unmanaged conflict.
        self.approved.retain(|path| {
            plan.ops
                .iter()
                .any(|op| op.adopts_unmanaged && &op.target_path == path)
                || plan
                    .conflicts
                    .iter()
                    .any(|c| c.kind == ConflictKind::UnmanagedExists && &c.target_path == path)
        });
        self.plan_id = self.plan_id.wrapping_add(1);
        let backups = self
            .store
            .list_sync_backups(&self.scope)
            .map_err(|e| format!("Failed to list backups: {e}"))?;
        let built = build_snapshot(
            &BuildInput {
                ctx: &self.ctx,
                store: &store_snapshot,
                report: &report,
                plan: &plan,
                plan_id: self.plan_id,
                backups: &backups,
            },
            &mut self.baseline,
        );
        self.last_plan = Some(plan);
        self.report = Some(report);
        self.snapshot = Arc::new(built);
        Ok(())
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
