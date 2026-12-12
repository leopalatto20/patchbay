use patchbay_core::{AgentId, Slug, normalize_slug};
use rune::TextEdit;

use crate::snapshot::{
    KiroPreviewFile, PromptCard, render_live_kiro_files, render_live_single_file,
};
use crate::state::{PromptPane, State, ToggleDisplayState, WorkerConnection};
use crate::worker::Command;

/// Two-step confirmation state for deleting the currently edited prompt module.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DeleteConfirmation {
    #[default]
    Idle,
    Armed,
}

/// Previous editor state captured before dispatching `Command::SavePrompt` so a failed save
/// restores the user's draft without losing edits.
#[derive(Debug, Clone)]
pub enum PromptSaveRollback {
    Creating { slug_input: Box<TextEdit> },
    Editing { loaded_markdown: String },
}

/// Explicit state machine for the System Prompts editor pane.
#[derive(Debug, Clone, Default)]
pub enum PromptEditorState {
    #[default]
    Empty,
    Creating {
        slug_input: Box<TextEdit>,
        body_input: TextEdit,
    },
    Editing {
        slug: Slug,
        body_input: TextEdit,
        loaded_markdown: String,
        delete: DeleteConfirmation,
    },
    Saving {
        seq: u64,
        slug: Slug,
        body_input: TextEdit,
        rollback: PromptSaveRollback,
    },
}

/// Encapsulates [`PromptEditorState`] with panic-free `TextEdit` lenses for Rune's `on_edit`.
#[derive(Debug, Clone, Default)]
pub struct PromptEditor {
    state: PromptEditorState,
    /// Inert fallback target if Rune delivers a stale edit callback after a mode transition.
    inactive_edit_sink: TextEdit,
}

impl PromptEditor {
    pub fn new() -> Self {
        Self {
            state: PromptEditorState::Empty,
            inactive_edit_sink: TextEdit::new(""),
        }
    }

    pub fn state(&self) -> &PromptEditorState {
        &self.state
    }

    pub fn is_creating(&self) -> bool {
        matches!(self.state, PromptEditorState::Creating { .. })
    }

    pub fn is_saving(&self) -> bool {
        matches!(self.state, PromptEditorState::Saving { .. })
    }

    pub fn selected_slug(&self) -> Option<&Slug> {
        match &self.state {
            PromptEditorState::Editing { slug, .. } | PromptEditorState::Saving { slug, .. } => {
                Some(slug)
            }
            PromptEditorState::Empty | PromptEditorState::Creating { .. } => None,
        }
    }

    #[cfg(test)]
    pub fn delete_confirmation(&self) -> DeleteConfirmation {
        match &self.state {
            PromptEditorState::Editing { delete, .. } => *delete,
            PromptEditorState::Empty
            | PromptEditorState::Creating { .. }
            | PromptEditorState::Saving { .. } => DeleteConfirmation::Idle,
        }
    }

    pub fn disarm_delete(&mut self) {
        if let PromptEditorState::Editing { delete, .. } = &mut self.state {
            *delete = DeleteConfirmation::Idle;
        }
    }

    pub fn slug_input_mut(&mut self) -> &mut TextEdit {
        match &mut self.state {
            PromptEditorState::Creating { slug_input, .. } => slug_input.as_mut(),
            _ => &mut self.inactive_edit_sink,
        }
    }

    pub fn body_input_mut(&mut self) -> &mut TextEdit {
        match &mut self.state {
            PromptEditorState::Creating { body_input, .. }
            | PromptEditorState::Editing { body_input, .. }
            | PromptEditorState::Saving { body_input, .. } => body_input,
            PromptEditorState::Empty => &mut self.inactive_edit_sink,
        }
    }

    pub fn is_dirty(&self) -> bool {
        match &self.state {
            PromptEditorState::Empty => false,
            PromptEditorState::Creating {
                slug_input,
                body_input,
            } => !slug_input.text.trim().is_empty() || !body_input.text.trim().is_empty(),
            PromptEditorState::Editing {
                body_input,
                loaded_markdown,
                ..
            } => body_input.text != *loaded_markdown,
            PromptEditorState::Saving { .. } => true,
        }
    }

    pub fn draft_slug_candidate(&self) -> Option<Slug> {
        match &self.state {
            PromptEditorState::Creating { slug_input, .. } => {
                normalize_slug(slug_input.text.trim())
            }
            _ => None,
        }
    }

    pub fn active_draft(&self) -> Option<(&Slug, &str)> {
        match &self.state {
            PromptEditorState::Editing {
                slug, body_input, ..
            }
            | PromptEditorState::Saving {
                slug, body_input, ..
            } => Some((slug, body_input.text.as_str())),
            PromptEditorState::Empty | PromptEditorState::Creating { .. } => None,
        }
    }

    pub fn abort_saving_on_disconnect(&mut self) {
        let prev = std::mem::take(&mut self.state);
        self.state = match prev {
            PromptEditorState::Saving {
                slug,
                body_input,
                rollback,
                ..
            } => match rollback {
                PromptSaveRollback::Creating { slug_input } => PromptEditorState::Creating {
                    slug_input,
                    body_input,
                },
                PromptSaveRollback::Editing { loaded_markdown } => PromptEditorState::Editing {
                    slug,
                    body_input,
                    loaded_markdown,
                    delete: DeleteConfirmation::Idle,
                },
            },
            other => other,
        };
    }
}

impl State {
    pub fn prompt_toggle_display(&self, prompt: &PromptCard, agent: AgentId) -> ToggleDisplayState {
        self.toggles.prompt_display(prompt, agent)
    }

    pub fn prompt_enabled(&self, prompt: &PromptCard, agent: AgentId) -> bool {
        self.prompt_toggle_display(prompt, agent).is_on()
    }

    pub fn selected_prompt_card(&self) -> Option<&PromptCard> {
        let slug = self.prompt_editor.selected_slug()?;
        self.snapshot.prompts.iter().find(|p| &p.slug == slug)
    }

    pub fn prompt_editor_dirty(&self) -> bool {
        self.prompt_editor.is_dirty()
    }

    pub fn draft_slug_candidate(&self) -> Option<Slug> {
        self.prompt_editor.draft_slug_candidate()
    }

    pub fn draft_slug_exists(&self) -> bool {
        self.draft_slug_candidate()
            .is_some_and(|slug| self.snapshot.prompts.iter().any(|p| p.slug == slug))
    }

    pub fn can_save_prompt(&self) -> bool {
        if self.busy() {
            return false;
        }
        match self.prompt_editor.state() {
            PromptEditorState::Creating { .. } => {
                self.draft_slug_candidate().is_some() && !self.draft_slug_exists()
            }
            PromptEditorState::Editing { .. } => self.prompt_editor.is_dirty(),
            PromptEditorState::Empty | PromptEditorState::Saving { .. } => false,
        }
    }

    pub fn select_prompt(&mut self, slug: Slug) {
        if let Some(card) = self.snapshot.prompts.iter().find(|p| p.slug == slug) {
            let raw = card.raw_markdown.clone();
            self.prompt_editor.state = PromptEditorState::Editing {
                slug,
                body_input: TextEdit::new(&raw),
                loaded_markdown: raw,
                delete: DeleteConfirmation::Idle,
            };
        }
    }

    pub fn start_new_prompt(&mut self) {
        self.prompt_editor.state = PromptEditorState::Creating {
            slug_input: Box::new(TextEdit::new("")),
            body_input: TextEdit::new(""),
        };
        self.prompt_pane = PromptPane::Editor;
    }

    pub fn cancel_or_revert_prompt(&mut self) {
        match &mut self.prompt_editor.state {
            PromptEditorState::Creating { .. } => {
                self.prompt_editor.state = PromptEditorState::Empty;
                self.sync_prompt_editor_with_snapshot(None, false);
            }
            PromptEditorState::Editing {
                body_input,
                loaded_markdown,
                delete,
                ..
            } => {
                *body_input = TextEdit::new(loaded_markdown.as_str());
                *delete = DeleteConfirmation::Idle;
            }
            PromptEditorState::Empty | PromptEditorState::Saving { .. } => {}
        }
    }

    pub fn save_current_prompt(&mut self) {
        if !self.can_save_prompt() {
            return;
        }
        let prev = std::mem::take(&mut self.prompt_editor.state);
        match prev {
            PromptEditorState::Creating {
                slug_input,
                body_input,
            } => {
                let Some(slug) = normalize_slug(slug_input.text.trim()) else {
                    self.prompt_editor.state = PromptEditorState::Creating {
                        slug_input,
                        body_input,
                    };
                    return;
                };
                let markdown = body_input.text.clone();
                let Some(seq) = self.send(Command::SavePrompt {
                    slug: slug.clone(),
                    markdown: markdown.clone(),
                }) else {
                    self.prompt_editor.state = PromptEditorState::Creating {
                        slug_input,
                        body_input,
                    };
                    return;
                };
                if matches!(self.worker, WorkerConnection::Connected { .. }) {
                    self.prompt_editor.state = PromptEditorState::Saving {
                        seq,
                        slug,
                        body_input,
                        rollback: PromptSaveRollback::Creating { slug_input },
                    };
                } else {
                    self.prompt_editor.state = PromptEditorState::Editing {
                        slug,
                        body_input,
                        loaded_markdown: markdown,
                        delete: DeleteConfirmation::Idle,
                    };
                }
            }
            PromptEditorState::Editing {
                slug,
                body_input,
                loaded_markdown,
                ..
            } => {
                let markdown = body_input.text.clone();
                let Some(seq) = self.send(Command::SavePrompt {
                    slug: slug.clone(),
                    markdown: markdown.clone(),
                }) else {
                    self.prompt_editor.state = PromptEditorState::Editing {
                        slug,
                        body_input,
                        loaded_markdown,
                        delete: DeleteConfirmation::Idle,
                    };
                    return;
                };
                if matches!(self.worker, WorkerConnection::Connected { .. }) {
                    self.prompt_editor.state = PromptEditorState::Saving {
                        seq,
                        slug,
                        body_input,
                        rollback: PromptSaveRollback::Editing { loaded_markdown },
                    };
                } else {
                    self.prompt_editor.state = PromptEditorState::Editing {
                        slug,
                        body_input,
                        loaded_markdown: markdown,
                        delete: DeleteConfirmation::Idle,
                    };
                }
            }
            other => {
                self.prompt_editor.state = other;
            }
        }
    }

    pub fn request_or_confirm_delete_prompt(&mut self) {
        let mut to_delete: Option<Slug> = None;
        if let PromptEditorState::Editing { slug, delete, .. } = &mut self.prompt_editor.state {
            match *delete {
                DeleteConfirmation::Idle => {
                    *delete = DeleteConfirmation::Armed;
                }
                DeleteConfirmation::Armed => {
                    *delete = DeleteConfirmation::Idle;
                    to_delete = Some(slug.clone());
                }
            }
        }
        if let Some(slug) = to_delete
            && !self.busy()
        {
            self.send(Command::DeletePrompt { slug });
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

    pub fn live_single_file_preview(&self, agent: AgentId) -> (String, usize) {
        render_live_single_file(
            &self.snapshot.prompts,
            |p| self.prompt_enabled(p, agent),
            self.prompt_editor.active_draft(),
        )
    }

    pub fn live_kiro_preview(&self) -> Vec<KiroPreviewFile> {
        render_live_kiro_files(
            &self.snapshot.prompts,
            |p| self.prompt_enabled(p, AgentId::Kiro),
            self.prompt_editor.active_draft(),
        )
    }

    pub fn select_kiro_preview(&mut self, slug: Slug) {
        self.preview_kiro_selection.pin(slug);
    }

    pub fn reconcile_kiro_preview_selection(&mut self) {
        let files = self.live_kiro_preview();
        self.preview_kiro_selection
            .reconcile(|slug| files.iter().any(|f| &f.slug == slug));
    }

    pub fn sync_prompt_editor_with_snapshot(&mut self, finished_seq: Option<u64>, had_error: bool) {
        let prev = std::mem::take(&mut self.prompt_editor.state);
        self.prompt_editor.state = match prev {
            PromptEditorState::Creating {
                slug_input,
                body_input,
            } => PromptEditorState::Creating {
                slug_input,
                body_input,
            },
            PromptEditorState::Saving {
                seq,
                slug,
                body_input,
                rollback,
            } => {
                if finished_seq.is_none_or(|done| done < seq) {
                    PromptEditorState::Saving {
                        seq,
                        slug,
                        body_input,
                        rollback,
                    }
                } else if had_error {
                    // Save failed on the worker: restore previous mode with user's draft intact.
                    match rollback {
                        PromptSaveRollback::Creating { slug_input } => {
                            PromptEditorState::Creating {
                                slug_input,
                                body_input,
                            }
                        }
                        PromptSaveRollback::Editing { loaded_markdown } => {
                            PromptEditorState::Editing {
                                slug,
                                body_input,
                                loaded_markdown,
                                delete: DeleteConfirmation::Idle,
                            }
                        }
                    }
                } else if let Some(card) = self.snapshot.prompts.iter().find(|p| p.slug == slug) {
                    let raw = card.raw_markdown.clone();
                    PromptEditorState::Editing {
                        slug,
                        body_input: TextEdit::new(&raw),
                        loaded_markdown: raw,
                        delete: DeleteConfirmation::Idle,
                    }
                } else {
                    match rollback {
                        PromptSaveRollback::Creating { slug_input } => {
                            PromptEditorState::Creating {
                                slug_input,
                                body_input,
                            }
                        }
                        PromptSaveRollback::Editing { loaded_markdown } => {
                            PromptEditorState::Editing {
                                slug,
                                body_input,
                                loaded_markdown,
                                delete: DeleteConfirmation::Idle,
                            }
                        }
                    }
                }
            }
            PromptEditorState::Editing {
                slug,
                mut body_input,
                mut loaded_markdown,
                ..
            } => {
                if let Some(card) = self.snapshot.prompts.iter().find(|p| p.slug == slug) {
                    if body_input.text == loaded_markdown {
                        if loaded_markdown != card.raw_markdown {
                            body_input = TextEdit::new(&card.raw_markdown);
                            loaded_markdown = card.raw_markdown.clone();
                        }
                    } else if body_input.text == card.raw_markdown {
                        loaded_markdown = card.raw_markdown.clone();
                    }
                    PromptEditorState::Editing {
                        slug,
                        body_input,
                        loaded_markdown,
                        delete: DeleteConfirmation::Idle,
                    }
                } else {
                    self.first_prompt_or_empty()
                }
            }
            PromptEditorState::Empty => self.first_prompt_or_empty(),
        };
    }

    fn first_prompt_or_empty(&self) -> PromptEditorState {
        if let Some(first) = self.snapshot.prompts.first() {
            let raw = first.raw_markdown.clone();
            PromptEditorState::Editing {
                slug: first.slug.clone(),
                body_input: TextEdit::new(&raw),
                loaded_markdown: raw,
                delete: DeleteConfirmation::Idle,
            }
        } else {
            PromptEditorState::Empty
        }
    }
}
