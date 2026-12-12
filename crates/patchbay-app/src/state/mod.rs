//! UI state: navigation, filters, expansion, and the latest worker snapshot. Handlers mutate
//! this state and queue worker commands; they never perform I/O themselves.
//!
//! - [`mod`] (this file): `State` struct, view/filter/selection/worker/toggle state machines, Rune hooks.
//! - [`skills`]: Skills filtering, typed card expansion, and import transitions.
//! - [`review`]: Review selection, filtering, and surface-scoped two-step rollback confirmation.
//! - [`prompts`]: System Prompts workbench explicit editor state machine, reorder, and live preview.

mod prompts;
mod review;
mod skills;

use std::num::NonZeroUsize;
use std::sync::Arc;
use std::sync::mpsc::TryRecvError;

use patchbay_core::{AgentId, Slug};
use rune::{TextEdit, Tx};

pub use prompts::{DeleteConfirmation, PromptEditor, PromptEditorState};
pub use review::RollbackConfirmState;
pub use skills::SkillExpansion;

use crate::snapshot::{AppSnapshot, PromptCard, SkillCard, TargetState, agent_index};
use crate::worker::{Activity, Command, Notice, Worker, WorkerEvent};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum View {
    #[default]
    Skills,
    Prompts,
    Review,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StatusFilter {
    #[default]
    All,
    Canonical,
    Unmanaged,
    Issues,
}

impl StatusFilter {
    pub const ALL: [StatusFilter; 4] = [
        StatusFilter::All,
        StatusFilter::Canonical,
        StatusFilter::Unmanaged,
        StatusFilter::Issues,
    ];

    pub fn label(self) -> &'static str {
        match self {
            StatusFilter::All => "All",
            StatusFilter::Canonical => "Canonical",
            StatusFilter::Unmanaged => "Unmanaged",
            StatusFilter::Issues => "Issues",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            StatusFilter::All => "all",
            StatusFilter::Canonical => "canonical",
            StatusFilter::Unmanaged => "unmanaged",
            StatusFilter::Issues => "issues",
        }
    }

    pub fn shows_canonical(self) -> bool {
        matches!(self, StatusFilter::All | StatusFilter::Canonical)
    }

    pub fn shows_unmanaged(self) -> bool {
        !matches!(self, StatusFilter::Canonical)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PromptPane {
    #[default]
    Editor,
    Preview,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ReviewPane {
    #[default]
    Changes,
    Backups,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReviewSelection {
    Op(String),
    Conflict(String),
}

/// Explicit selection state that eagerly reconciles stale pins back to `Auto`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum SelectionState<T> {
    /// Automatically follow the first visible item.
    #[default]
    Auto,
    /// Explicitly pinned by the user to an item visible in the current list.
    Pinned(T),
}

impl<T: Clone> SelectionState<T> {
    pub fn pin(&mut self, item: T) {
        *self = SelectionState::Pinned(item);
    }

    pub fn reconcile(&mut self, is_visible: impl FnOnce(&T) -> bool) {
        if let SelectionState::Pinned(item) = self
            && !is_visible(item)
        {
            *self = SelectionState::Auto;
        }
    }

    pub fn resolve(&self, first_visible: impl FnOnce() -> Option<T>) -> Option<T> {
        match self {
            SelectionState::Pinned(item) => Some(item.clone()),
            SelectionState::Auto => first_visible(),
        }
    }
}

/// Explicit busy/idle status of a connected background worker.
///
/// Uses `NonZeroUsize` so `Busy` with `0` inflight commands or `Idle` activity is unrepresentable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WorkerStatus {
    #[default]
    Idle,
    Busy {
        inflight: NonZeroUsize,
        activity: Activity,
    },
}

impl WorkerStatus {
    pub fn label(self) -> &'static str {
        match self {
            WorkerStatus::Idle => "Idle",
            WorkerStatus::Busy { activity, .. } => activity.label(),
        }
    }

    pub fn is_busy(self) -> bool {
        matches!(self, WorkerStatus::Busy { .. })
    }

    pub fn active_activity(self) -> Option<Activity> {
        match self {
            WorkerStatus::Idle => None,
            WorkerStatus::Busy { activity, .. } => Some(activity),
        }
    }

    fn on_enqueued(&mut self, activity: Activity) {
        *self = match *self {
            WorkerStatus::Idle => WorkerStatus::Busy {
                inflight: NonZeroUsize::MIN,
                activity,
            },
            WorkerStatus::Busy { inflight, activity } => WorkerStatus::Busy {
                inflight: inflight.saturating_add(1),
                activity,
            },
        };
    }

    fn on_started(&mut self, activity: Activity) {
        *self = match *self {
            WorkerStatus::Idle => WorkerStatus::Busy {
                inflight: NonZeroUsize::MIN,
                activity,
            },
            WorkerStatus::Busy { inflight, .. } => WorkerStatus::Busy { inflight, activity },
        };
    }

    fn on_finished(&mut self) {
        *self = match *self {
            WorkerStatus::Idle => WorkerStatus::Idle,
            WorkerStatus::Busy { inflight, activity } => match NonZeroUsize::new(inflight.get() - 1)
            {
                Some(remaining) => WorkerStatus::Busy {
                    inflight: remaining,
                    activity,
                },
                None => WorkerStatus::Idle,
            },
        };
    }
}

/// Explicit lifecycle state of the UI-to-worker connection.
pub enum WorkerConnection {
    /// Headless fixture/test mode without a worker thread; commands are recorded in `outbox`.
    Detached { outbox: Vec<Command> },
    /// Worker could not be started at app launch (e.g., `HOME` unset or thread spawn error).
    Failed,
    /// Live worker thread connected and processing commands.
    Connected {
        worker: Worker,
        status: WorkerStatus,
    },
    /// Live worker channel disconnected unexpectedly.
    Disconnected,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResourceToggle {
    Skill,
    Prompt,
}

/// An optimistic toggle shown until the worker's snapshot for `seq` arrives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingToggle {
    pub seq: u64,
    pub kind: ResourceToggle,
    pub slug: Slug,
    pub agent: AgentId,
    pub enabled: bool,
}

/// Effective toggle display state for a single `(resource, agent)` pill.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToggleDisplayState {
    OffClean,
    OffDirty,
    OnClean,
    OnDirty,
}

impl ToggleDisplayState {
    pub fn from_flags(enabled: bool, dirty: bool) -> Self {
        match (enabled, dirty) {
            (false, false) => Self::OffClean,
            (false, true) => Self::OffDirty,
            (true, false) => Self::OnClean,
            (true, true) => Self::OnDirty,
        }
    }

    pub fn is_on(self) -> bool {
        matches!(self, Self::OnClean | Self::OnDirty)
    }

    pub fn is_dirty(self) -> bool {
        matches!(self, Self::OffDirty | Self::OnDirty)
    }
}

/// Explicit optimistic toggle overlay synchronized via worker sequence numbers.
#[derive(Debug, Clone, Default)]
pub struct ToggleTracker {
    pending: Vec<PendingToggle>,
}

impl ToggleTracker {
    pub fn stage(&mut self, seq: u64, kind: ResourceToggle, slug: Slug, agent: AgentId, enabled: bool) {
        self.pending
            .retain(|t| !(t.kind == kind && t.slug == slug && t.agent == agent));
        self.pending.push(PendingToggle {
            seq,
            kind,
            slug,
            agent,
            enabled,
        });
    }

    pub fn reconcile_finished(&mut self, seq: u64) {
        self.pending.retain(|t| t.seq > seq);
    }

    pub fn clear(&mut self) {
        self.pending.clear();
    }

    fn overlay(&self, kind: ResourceToggle, slug: &Slug, agent: AgentId) -> Option<bool> {
        self.pending
            .iter()
            .rev()
            .find(|t| t.kind == kind && &t.slug == slug && t.agent == agent)
            .map(|t| t.enabled)
    }

    pub fn skill_display(&self, skill: &SkillCard, agent: AgentId) -> ToggleDisplayState {
        let i = agent_index(agent);
        let confirmed_on = skill.enabled[i];
        let target = skill.targets[i];
        let Some(desired_on) = self.overlay(ResourceToggle::Skill, &skill.slug, agent) else {
            return ToggleDisplayState::from_flags(confirmed_on, skill.dirty[i]);
        };
        if desired_on == confirmed_on {
            return ToggleDisplayState::from_flags(confirmed_on, skill.dirty[i]);
        }
        let optimistic_dirty = match target {
            TargetState::Synced => true,         // on -> off: pending remove
            TargetState::Off => true,            // off -> on: pending create
            TargetState::PendingCreate => false, // on -> off: cancels pending create
            TargetState::PendingRemove => false, // off -> on: cancels pending remove
            TargetState::PendingUpdate | TargetState::Conflict => true,
            TargetState::NotInstalled => false,
        };
        ToggleDisplayState::from_flags(desired_on, optimistic_dirty)
    }

    pub fn prompt_display(&self, prompt: &PromptCard, agent: AgentId) -> ToggleDisplayState {
        let i = agent_index(agent);
        let confirmed_on = prompt.enabled[i];
        let confirmed_dirty = prompt.dirty[i];
        match self.overlay(ResourceToggle::Prompt, &prompt.slug, agent) {
            Some(desired_on) => {
                ToggleDisplayState::from_flags(desired_on, confirmed_dirty ^ (desired_on != confirmed_on))
            }
            None => ToggleDisplayState::from_flags(confirmed_on, confirmed_dirty),
        }
    }
}

pub struct State {
    pub worker: WorkerConnection,
    pub snapshot: Arc<AppSnapshot>,
    pub view: View,
    pub search: TextEdit,
    pub agent_filter: Option<AgentId>,
    pub status_filter: StatusFilter,
    pub skill_expansion: SkillExpansion,
    pub review_pane: ReviewPane,
    pub review_agent_filter: Option<AgentId>,
    pub review_selection: SelectionState<ReviewSelection>,
    pub rollback_confirm: RollbackConfirmState,
    pub prompt_pane: PromptPane,
    pub preview_agent: AgentId,
    pub preview_kiro_selection: SelectionState<Slug>,
    pub prompt_editor: PromptEditor,
    pub toggles: ToggleTracker,
    pub notice: Option<Notice>,
}

impl State {
    pub fn new(worker: Option<Worker>, snapshot: AppSnapshot) -> Self {
        let connection = match worker {
            Some(worker) => WorkerConnection::Connected {
                worker,
                status: WorkerStatus::Idle,
            },
            None => WorkerConnection::Detached { outbox: Vec::new() },
        };
        Self::with_connection(connection, snapshot)
    }

    pub fn failed(message: String) -> Self {
        let mut s = Self::with_connection(WorkerConnection::Failed, AppSnapshot::default());
        s.notice = Some(Notice::Error(message));
        s
    }

    fn with_connection(worker: WorkerConnection, snapshot: AppSnapshot) -> Self {
        let mut s = Self {
            worker,
            snapshot: Arc::new(snapshot),
            view: View::Skills,
            search: TextEdit::new(""),
            agent_filter: None,
            status_filter: StatusFilter::All,
            skill_expansion: SkillExpansion::Collapsed,
            review_pane: ReviewPane::Changes,
            review_agent_filter: None,
            review_selection: SelectionState::Auto,
            rollback_confirm: RollbackConfirmState::Idle,
            prompt_pane: PromptPane::Editor,
            preview_agent: AgentId::Antigravity,
            preview_kiro_selection: SelectionState::Auto,
            prompt_editor: PromptEditor::new(),
            toggles: ToggleTracker::default(),
            notice: None,
        };
        s.sync_prompt_editor_with_snapshot(None, false);
        s.reconcile_selections();
        s
    }

    pub fn worker_status(&self) -> WorkerStatus {
        match &self.worker {
            WorkerConnection::Connected { status, .. } => *status,
            WorkerConnection::Detached { .. }
            | WorkerConnection::Failed
            | WorkerConnection::Disconnected => WorkerStatus::Idle,
        }
    }

    pub fn busy(&self) -> bool {
        self.worker_status().is_busy()
    }

    #[cfg(test)]
    pub fn outbox(&self) -> &[Command] {
        match &self.worker {
            WorkerConnection::Detached { outbox } => outbox,
            WorkerConnection::Failed
            | WorkerConnection::Connected { .. }
            | WorkerConnection::Disconnected => &[],
        }
    }

    pub fn set_view(&mut self, view: View) {
        if self.view != view {
            self.rollback_confirm.cancel();
            self.prompt_editor.disarm_delete();
            self.view = view;
        }
    }

    pub fn set_prompt_pane(&mut self, pane: PromptPane) {
        if self.prompt_pane != pane {
            if pane != PromptPane::Editor {
                self.prompt_editor.disarm_delete();
            }
            self.prompt_pane = pane;
            if pane == PromptPane::Preview {
                self.reconcile_kiro_preview_selection();
            }
        }
    }

    /// Queues a worker command. Returns its sequence number.
    pub fn send(&mut self, command: Command) -> Option<u64> {
        let activity = command.activity();
        match &mut self.worker {
            WorkerConnection::Connected { worker, status } => match worker.send(command) {
                Some(seq) => {
                    status.on_enqueued(activity);
                    Some(seq)
                }
                None => {
                    self.handle_worker_disconnected();
                    None
                }
            },
            WorkerConnection::Detached { outbox } => {
                outbox.push(command);
                Some(outbox.len() as u64)
            }
            WorkerConnection::Disconnected => {
                self.notice = Some(Notice::Error("Worker stopped".to_owned()));
                None
            }
            WorkerConnection::Failed => None,
        }
    }

    fn handle_worker_disconnected(&mut self) {
        self.worker = WorkerConnection::Disconnected;
        self.toggles.clear();
        self.rollback_confirm.cancel();
        self.prompt_editor.abort_saving_on_disconnect();
        self.skill_expansion.abort_importing_on_disconnect();
        self.notice = Some(Notice::Error("Worker stopped".to_owned()));
    }

    /// Applies one worker event. Returns true when visible state changed.
    pub fn apply_event(&mut self, event: WorkerEvent) -> bool {
        match event {
            WorkerEvent::Started { activity } => {
                if let WorkerConnection::Connected { status, .. } = &mut self.worker {
                    status.on_started(activity);
                }
            }
            WorkerEvent::Finished {
                seq,
                snapshot,
                notice,
            } => {
                let had_error = matches!(notice, Some(Notice::Error(_)));
                self.snapshot = snapshot;
                self.toggles.reconcile_finished(seq);
                if let WorkerConnection::Connected { status, .. } = &mut self.worker {
                    status.on_finished();
                }
                self.notice = notice;
                self.rollback_confirm.cancel();
                self.skill_expansion.reconcile_finished(seq, &self.snapshot);
                self.sync_prompt_editor_with_snapshot(Some(seq), had_error);
                self.reconcile_selections();
            }
        }
        true
    }

    /// Drains every pending worker event (called from `poll`).
    pub fn drain_worker(&mut self) -> bool {
        let mut changed = false;
        while let WorkerConnection::Connected { worker, .. } = &self.worker {
            match worker.try_recv() {
                Ok(event) => changed |= self.apply_event(event),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.handle_worker_disconnected();
                    changed = true;
                    break;
                }
            }
        }
        changed
    }

    pub fn toggle_skill(&mut self, slug: &Slug, agent: AgentId) {
        let current = self
            .snapshot
            .skills
            .iter()
            .find(|s| &s.slug == slug)
            .map(|s| self.toggles.skill_display(s, agent).is_on());
        let Some(current) = current else { return };
        self.queue_toggle(ResourceToggle::Skill, slug, agent, !current);
    }

    pub fn toggle_prompt(&mut self, slug: &Slug, agent: AgentId) {
        let current = self
            .snapshot
            .prompts
            .iter()
            .find(|p| &p.slug == slug)
            .map(|p| self.toggles.prompt_display(p, agent).is_on());
        let Some(current) = current else { return };
        self.queue_toggle(ResourceToggle::Prompt, slug, agent, !current);
    }

    fn queue_toggle(&mut self, kind: ResourceToggle, slug: &Slug, agent: AgentId, enabled: bool) {
        let command = match kind {
            ResourceToggle::Skill => Command::SetSkillEnabled {
                slug: slug.clone(),
                agent,
                enabled,
            },
            ResourceToggle::Prompt => Command::SetPromptEnabled {
                slug: slug.clone(),
                agent,
                enabled,
            },
        };
        if let Some(seq) = self.send(command)
            && matches!(self.worker, WorkerConnection::Connected { .. })
        {
            self.toggles.stage(seq, kind, slug.clone(), agent, enabled);
        }
    }

    pub fn reconcile_selections(&mut self) {
        self.reconcile_review_selection();
        self.reconcile_kiro_preview_selection();
    }
}

/// Rune `setup` hook: connect the worker to the app's waker and start the first scan.
pub fn setup(s: &mut State, waker: rune::Waker) {
    if let WorkerConnection::Connected { worker, .. } = &s.worker {
        worker.set_waker(waker);
        s.send(Command::Rescan);
    } else if matches!(s.worker, WorkerConnection::Detached { .. }) {
        s.send(Command::Rescan);
    }
}

/// Rune `poll` hook: land worker events before input routes.
pub fn poll(s: &mut State, _t: f64, _tx: &mut Tx) -> bool {
    s.drain_worker()
}
