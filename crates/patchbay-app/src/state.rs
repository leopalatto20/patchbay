//! UI state: navigation, filters, expansion, and the latest worker snapshot. Handlers mutate
//! this state and queue worker commands; they never perform I/O themselves.

use std::sync::Arc;
use std::sync::mpsc::TryRecvError;

use patchbay_adapters::normalize_slug;
use patchbay_core::{AgentId, Slug};
use rune::{TextEdit, Tx};

use crate::snapshot::{
    AppSnapshot, ConflictRow, KiroPreviewFile, OpRow, PromptCard, SkillCard, UnmanagedCard,
    agent_index, render_live_kiro_files, render_live_single_file,
};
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

    pub fn skill_enabled(&self, skill: &SkillCard, agent: AgentId) -> bool {
        let i = agent_index(agent);
        self.toggle_state(
            ResourceToggle::Skill,
            &skill.slug,
            agent,
            skill.enabled[i],
            skill.dirty[i],
        )
        .0
    }

    pub fn search_query(&self) -> String {
        self.search.text.trim().to_lowercase()
    }

    pub fn visible_canonical(&self) -> Vec<&SkillCard> {
        if !self.status_filter.shows_canonical() {
            return Vec::new();
        }
        let q = self.search_query();
        self.snapshot
            .skills
            .iter()
            .filter(|s| self.agent_filter.is_none_or(|a| self.skill_enabled(s, a)))
            .filter(|s| matches_query(&q, &[&s.name, s.slug.as_str(), &s.description]))
            .collect()
    }

    pub fn visible_unmanaged(&self) -> Vec<&UnmanagedCard> {
        if !self.status_filter.shows_unmanaged() {
            return Vec::new();
        }
        let q = self.search_query();
        self.snapshot
            .unmanaged
            .iter()
            .filter(|u| self.status_filter != StatusFilter::Issues || u.has_issue())
            .filter(|u| self.agent_filter.is_none_or(|a| u.observed.contains(&a)))
            .filter(|u| {
                matches_query(
                    &q,
                    &[
                        &u.name,
                        u.slug.as_str(),
                        u.description.as_deref().unwrap_or(""),
                        &u.source_label,
                    ],
                )
            })
            .collect()
    }

    pub fn toggle_expanded(&mut self, id: String) {
        self.expanded = if self.expanded.as_deref() == Some(id.as_str()) {
            None
        } else {
            Some(id)
        };
    }

    pub fn select_review_op(&mut self, key: String) {
        self.selected_review_item = Some(ReviewSelection::Op(key));
    }

    pub fn select_review_conflict(&mut self, key: String) {
        self.selected_review_item = Some(ReviewSelection::Conflict(key));
    }

    pub fn filtered_review_conflicts(&self) -> Vec<&ConflictRow> {
        self.snapshot
            .review
            .conflicts
            .iter()
            .filter(|c| self.review_agent_filter.is_none_or(|a| c.agent == a))
            .collect()
    }

    pub fn filtered_review_ops(&self) -> Vec<&OpRow> {
        self.snapshot
            .review
            .ops
            .iter()
            .filter(|o| self.review_agent_filter.is_none_or(|a| o.agent == a))
            .collect()
    }

    /// Returns the currently selected review item if it is still visible under the active filter;
    /// otherwise falls back to the first visible conflict or operation.
    pub fn active_review_selection(&self) -> Option<ReviewSelection> {
        let conflicts = self.filtered_review_conflicts();
        let ops = self.filtered_review_ops();
        if let Some(sel) = &self.selected_review_item {
            let still_present = match sel {
                ReviewSelection::Conflict(k) => conflicts.iter().any(|c| &c.key == k),
                ReviewSelection::Op(k) => ops.iter().any(|o| &o.key == k),
            };
            if still_present {
                return Some(sel.clone());
            }
        }
        if let Some(first) = conflicts.first() {
            Some(ReviewSelection::Conflict(first.key.clone()))
        } else {
            ops.first().map(|o| ReviewSelection::Op(o.key.clone()))
        }
    }

    pub fn request_or_confirm_rollback(&mut self, snapshot_id: String) {
        if self.confirm_rollback_id.as_deref() == Some(snapshot_id.as_str()) {
            self.confirm_rollback_id = None;
            if !self.busy() {
                if self.snapshot.latest_backup.as_deref() == Some(snapshot_id.as_str()) {
                    self.send(Command::RollbackLast);
                } else {
                    self.send(Command::RollbackSnapshot { snapshot_id });
                }
            }
        } else {
            self.confirm_rollback_id = Some(snapshot_id);
        }
    }

    pub fn cancel_rollback_confirm(&mut self) {
        self.confirm_rollback_id = None;
    }

    pub fn import_skill(&mut self, slug: Slug) {
        if !self.busy() {
            self.expanded = Some(format!("can:{slug}"));
            self.send(Command::ImportSkill { slug });
        }
    }

    // -------------------------------------------------------------------------
    // System Prompts workbench helpers
    // -------------------------------------------------------------------------

    pub fn prompt_enabled(&self, prompt: &PromptCard, agent: AgentId) -> bool {
        let i = agent_index(agent);
        self.toggle_state(
            ResourceToggle::Prompt,
            &prompt.slug,
            agent,
            prompt.enabled[i],
            prompt.dirty[i],
        )
        .0
    }

    pub fn selected_prompt_card(&self) -> Option<&PromptCard> {
        if self.creating_prompt {
            return None;
        }
        let slug = self.selected_prompt.as_ref()?;
        self.snapshot.prompts.iter().find(|p| &p.slug == slug)
    }

    pub fn prompt_editor_dirty(&self) -> bool {
        if self.creating_prompt {
            !self.prompt_slug_input.text.trim().is_empty()
                || !self.prompt_body_input.text.trim().is_empty()
        } else {
            self.selected_prompt.is_some()
                && self.prompt_body_input.text != self.prompt_loaded_markdown
        }
    }

    pub fn draft_slug_candidate(&self) -> Option<Slug> {
        normalize_slug(self.prompt_slug_input.text.trim())
    }

    pub fn draft_slug_exists(&self) -> bool {
        self.draft_slug_candidate()
            .is_some_and(|slug| self.snapshot.prompts.iter().any(|p| p.slug == slug))
    }

    pub fn can_save_prompt(&self) -> bool {
        if self.busy() {
            return false;
        }
        if self.creating_prompt {
            self.draft_slug_candidate().is_some() && !self.draft_slug_exists()
        } else {
            self.selected_prompt.is_some() && self.prompt_editor_dirty()
        }
    }

    pub fn select_prompt(&mut self, slug: Slug) {
        if let Some(card) = self.snapshot.prompts.iter().find(|p| p.slug == slug) {
            let raw = card.raw_markdown.clone();
            self.creating_prompt = false;
            self.selected_prompt = Some(slug);
            self.prompt_body_input = TextEdit::new(&raw);
            self.prompt_loaded_markdown = raw;
            self.confirm_delete_prompt = None;
        }
    }

    pub fn start_new_prompt(&mut self) {
        self.creating_prompt = true;
        self.selected_prompt = None;
        self.prompt_slug_input = TextEdit::new("");
        self.prompt_body_input = TextEdit::new("");
        self.prompt_loaded_markdown.clear();
        self.confirm_delete_prompt = None;
        self.prompt_pane = PromptPane::Editor;
    }

    pub fn cancel_or_revert_prompt(&mut self) {
        self.confirm_delete_prompt = None;
        if self.creating_prompt {
            self.creating_prompt = false;
            self.prompt_slug_input = TextEdit::new("");
            self.prompt_body_input = TextEdit::new("");
            self.prompt_loaded_markdown.clear();
            self.sync_prompt_editor_with_snapshot();
        } else {
            let baseline = self.prompt_loaded_markdown.clone();
            self.prompt_body_input = TextEdit::new(&baseline);
        }
    }

    pub fn save_current_prompt(&mut self) {
        if !self.can_save_prompt() {
            return;
        }
        let markdown = self.prompt_body_input.text.clone();
        if self.creating_prompt {
            let Some(slug) = self.draft_slug_candidate() else {
                return;
            };
            self.creating_prompt = false;
            self.selected_prompt = Some(slug.clone());
            self.prompt_loaded_markdown = markdown.clone();
            self.confirm_delete_prompt = None;
            self.send(Command::SavePrompt { slug, markdown });
        } else if let Some(slug) = self.selected_prompt.clone() {
            self.prompt_loaded_markdown = markdown.clone();
            self.confirm_delete_prompt = None;
            self.send(Command::SavePrompt { slug, markdown });
        }
    }

    pub fn request_or_confirm_delete_prompt(&mut self) {
        let Some(slug) = self.selected_prompt.clone() else {
            return;
        };
        if self.confirm_delete_prompt.as_ref() == Some(&slug) {
            self.confirm_delete_prompt = None;
            if !self.busy() {
                self.send(Command::DeletePrompt { slug });
            }
        } else {
            self.confirm_delete_prompt = Some(slug);
        }
    }

    pub fn move_prompt(&mut self, slug: &Slug, delta: isize) {
        if self.busy() {
            return;
        }
        let Some(idx) = self.snapshot.prompts.iter().position(|p| &p.slug == slug) else {
            return;
        };
        let target = idx as isize + delta;
        if target < 0 || target as usize >= self.snapshot.prompts.len() {
            return;
        }
        let mut ordered: Vec<Slug> = self
            .snapshot
            .prompts
            .iter()
            .map(|p| p.slug.clone())
            .collect();
        ordered.swap(idx, target as usize);
        self.send(Command::ReorderPrompts { ordered });
    }

    fn active_prompt_draft(&self) -> Option<(&Slug, &str)> {
        if self.creating_prompt {
            None
        } else {
            self.selected_prompt
                .as_ref()
                .map(|slug| (slug, self.prompt_body_input.text.as_str()))
        }
    }

    pub fn live_single_file_preview(&self, agent: AgentId) -> (String, usize) {
        render_live_single_file(
            &self.snapshot.prompts,
            |p| self.prompt_enabled(p, agent),
            self.active_prompt_draft(),
        )
    }

    pub fn live_kiro_preview(&self) -> Vec<KiroPreviewFile> {
        render_live_kiro_files(
            &self.snapshot.prompts,
            |p| self.prompt_enabled(p, AgentId::Kiro),
            self.active_prompt_draft(),
        )
    }

    pub fn sync_prompt_editor_with_snapshot(&mut self) {
        if self.creating_prompt {
            return;
        }
        if let Some(slug) = self.selected_prompt.clone()
            && let Some(card) = self.snapshot.prompts.iter().find(|p| p.slug == slug)
        {
            if self.prompt_body_input.text == self.prompt_loaded_markdown {
                if self.prompt_loaded_markdown != card.raw_markdown {
                    self.prompt_body_input = TextEdit::new(&card.raw_markdown);
                    self.prompt_loaded_markdown = card.raw_markdown.clone();
                }
            } else if self.prompt_body_input.text == card.raw_markdown {
                self.prompt_loaded_markdown = card.raw_markdown.clone();
            }
            return;
        }
        if let Some(first) = self.snapshot.prompts.first() {
            let raw = first.raw_markdown.clone();
            self.selected_prompt = Some(first.slug.clone());
            self.prompt_body_input = TextEdit::new(&raw);
            self.prompt_loaded_markdown = raw;
            self.confirm_delete_prompt = None;
        } else {
            self.selected_prompt = None;
            self.prompt_body_input = TextEdit::new("");
            self.prompt_loaded_markdown.clear();
            self.confirm_delete_prompt = None;
        }
    }
}

fn matches_query(q: &str, fields: &[&str]) -> bool {
    q.is_empty() || fields.iter().any(|f| f.to_lowercase().contains(q))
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
