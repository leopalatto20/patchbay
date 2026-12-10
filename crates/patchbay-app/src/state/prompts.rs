use patchbay_core::{AgentId, Slug, normalize_slug};
use rune::TextEdit;

use crate::snapshot::{
    KiroPreviewFile, PromptCard, agent_index, render_live_kiro_files, render_live_single_file,
};
use crate::state::{PromptPane, ResourceToggle, State};
use crate::worker::Command;

impl State {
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
