//! UI state: navigation, filters, expansion, and the latest worker snapshot. Handlers mutate
//! this state and queue worker commands; they never perform I/O themselves.
//!
//! - [`mod`] (this file): `State` struct, view/filter enums, worker bridge, optimistic toggles, Rune hooks.
//! - [`skills`]: Skills filtering, expansion, and import actions.
//! - [`review`]: Review selection, filtering, and two-step rollback confirmation.
//! - [`prompts`]: System Prompts workbench CRUD, editor drafts, reorder, and live preview helpers.

mod prompts;
mod review;
mod skills;

use std::sync::Arc;
use std::sync::mpsc::TryRecvError;

use patchbay_core::{AgentId, Slug};
use rune::{TextEdit, Tx};

use crate::snapshot::{AppSnapshot, agent_index};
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

pub struct State {
    pub worker: Option<Worker>,
    pub worker_stopped: bool,
    pub snapshot: Arc<AppSnapshot>,
    pub activity: Activity,
    pub inflight: usize,
    pub view: View,
    pub search: TextEdit,
    pub agent_filter: Option<AgentId>,
    pub status_filter: StatusFilter,
    /// Expanded skill card: `can:<slug>` or `unm:<slug>`.
    pub expanded: Option<String>,
    pub review_pane: ReviewPane,
    pub review_agent_filter: Option<AgentId>,
    pub selected_review_item: Option<ReviewSelection>,
    pub confirm_rollback_id: Option<String>,
    pub prompt_pane: PromptPane,
    pub preview_agent: AgentId,
    pub preview_kiro_slug: Option<Slug>,
    pub selected_prompt: Option<Slug>,
    pub creating_prompt: bool,
    pub prompt_slug_input: TextEdit,
    pub prompt_body_input: TextEdit,
    pub prompt_loaded_markdown: String,
    pub confirm_delete_prompt: Option<Slug>,
    pub pending_toggles: Vec<PendingToggle>,
    pub notice: Option<Notice>,
    /// Commands queued while no worker is attached (fixture-only UI tests).
    pub outbox: Vec<Command>,
}

impl State {
    pub fn new(worker: Option<Worker>, snapshot: AppSnapshot) -> Self {
        let mut s = Self {
            worker,
            worker_stopped: false,
            snapshot: Arc::new(snapshot),
            activity: Activity::Idle,
            inflight: 0,
            view: View::Skills,
            search: TextEdit::new(""),
            agent_filter: None,
            status_filter: StatusFilter::All,
            expanded: None,
            review_pane: ReviewPane::Changes,
            review_agent_filter: None,
            selected_review_item: None,
            confirm_rollback_id: None,
            prompt_pane: PromptPane::Editor,
            preview_agent: AgentId::Antigravity,
            preview_kiro_slug: None,
            selected_prompt: None,
            creating_prompt: false,
            prompt_slug_input: TextEdit::new(""),
            prompt_body_input: TextEdit::new(""),
            prompt_loaded_markdown: String::new(),
            confirm_delete_prompt: None,
            pending_toggles: Vec::new(),
            notice: None,
            outbox: Vec::new(),
        };
        s.sync_prompt_editor_with_snapshot();
        s
    }

    pub fn busy(&self) -> bool {
        self.inflight > 0
    }

    /// Queues a worker command. Returns its sequence number.
    pub fn send(&mut self, command: Command) -> Option<u64> {
        if self.worker_stopped {
            self.notice = Some(Notice::Error("Worker stopped".to_owned()));
            return None;
        }
        let activity = command.activity();
        match self.worker.as_mut() {
            Some(worker) => match worker.send(command) {
                Some(seq) => {
                    self.inflight += 1;
                    if self.activity == Activity::Idle {
                        self.activity = activity;
                    }
                    Some(seq)
                }
                None => {
                    self.handle_worker_disconnected();
                    None
                }
            },
            None => {
                self.outbox.push(command);
                Some(self.outbox.len() as u64)
            }
        }
    }

    fn handle_worker_disconnected(&mut self) {
        self.worker = None;
        self.worker_stopped = true;
        self.inflight = 0;
        self.activity = Activity::Idle;
        self.pending_toggles.clear();
        self.notice = Some(Notice::Error("Worker stopped".to_owned()));
    }

    /// Applies one worker event. Returns true when visible state changed.
    pub fn apply_event(&mut self, event: WorkerEvent) -> bool {
        match event {
            WorkerEvent::Started { activity, .. } => {
                self.activity = activity;
            }
            WorkerEvent::Finished {
                seq,
                snapshot,
                notice,
            } => {
                self.snapshot = snapshot;
                self.pending_toggles.retain(|t| t.seq > seq);
                self.inflight = self.inflight.saturating_sub(1);
                if self.inflight == 0 {
                    self.activity = Activity::Idle;
                }
                self.notice = notice;
                self.confirm_rollback_id = None;
                self.sync_prompt_editor_with_snapshot();
            }
        }
        true
    }

    /// Drains every pending worker event (called from `poll`).
    pub fn drain_worker(&mut self) -> bool {
        let mut changed = false;
        while let Some(worker) = self.worker.as_ref() {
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
            .map(|s| self.skill_enabled(s, agent));
        let Some(current) = current else { return };
        self.queue_toggle(ResourceToggle::Skill, slug, agent, !current);
    }

    pub fn toggle_prompt(&mut self, slug: &Slug, agent: AgentId) {
        let current = self
            .snapshot
            .prompts
            .iter()
            .find(|p| &p.slug == slug)
            .map(|p| {
                self.overlay(ResourceToggle::Prompt, slug, agent)
                    .unwrap_or(p.enabled[agent_index(agent)])
            });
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
        if let Some(seq) = self.send(command) {
            self.pending_toggles
                .retain(|t| !(t.kind == kind && &t.slug == slug && t.agent == agent));
            if self.worker.is_some() {
                self.pending_toggles.push(PendingToggle {
                    seq,
                    kind,
                    slug: slug.clone(),
                    agent,
                    enabled,
                });
            }
        }
    }

    fn overlay(&self, kind: ResourceToggle, slug: &Slug, agent: AgentId) -> Option<bool> {
        self.pending_toggles
            .iter()
            .rev()
            .find(|t| t.kind == kind && &t.slug == slug && t.agent == agent)
            .map(|t| t.enabled)
    }

    /// Effective toggle state (optimistic while the worker applies it) and dirty pip.
    pub fn toggle_state(
        &self,
        kind: ResourceToggle,
        slug: &Slug,
        agent: AgentId,
        enabled: bool,
        dirty: bool,
    ) -> (bool, bool) {
        match self.overlay(kind, slug, agent) {
            Some(on) => (on, dirty ^ (on != enabled)),
            None => (enabled, dirty),
        }
    }
}

/// Rune `setup` hook: connect the worker to the app's waker and start the first scan.
pub fn setup(s: &mut State, waker: rune::Waker) {
    if let Some(worker) = &s.worker {
        worker.set_waker(waker);
    }
    s.send(Command::Rescan);
}

/// Rune `poll` hook: land worker events before input routes.
pub fn poll(s: &mut State, _t: f64, _tx: &mut Tx) -> bool {
    s.drain_worker()
}
