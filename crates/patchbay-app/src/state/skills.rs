use std::path::PathBuf;

use patchbay_core::{AgentId, Slug};

use crate::snapshot::{AppSnapshot, SkillCard, UnmanagedCard};
use crate::state::{State, StatusFilter, ToggleDisplayState, WorkerConnection};
use crate::worker::Command;

/// Explicit expansion state for the Skills view accordion (replaces `"can:"`/`"unm:"` strings).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum SkillExpansion {
    #[default]
    Collapsed,
    Canonical(Slug),
    Unmanaged(Slug),
    /// Import is in flight; expands `Canonical(slug)` on success or falls back to `Unmanaged(slug)`.
    ImportingToCanonical { seq: u64, slug: Slug },
}

impl SkillExpansion {
    pub fn is_canonical_expanded(&self, slug: &Slug) -> bool {
        matches!(self, SkillExpansion::Canonical(s) if s == slug)
    }

    pub fn is_unmanaged_expanded(&self, slug: &Slug) -> bool {
        matches!(self, SkillExpansion::Unmanaged(s) if s == slug)
    }

    pub fn toggle_canonical(&mut self, slug: Slug) {
        *self = match self {
            SkillExpansion::Canonical(s) if *s == slug => SkillExpansion::Collapsed,
            _ => SkillExpansion::Canonical(slug),
        };
    }

    pub fn toggle_unmanaged(&mut self, slug: Slug) {
        *self = match self {
            SkillExpansion::Unmanaged(s) if *s == slug => SkillExpansion::Collapsed,
            _ => SkillExpansion::Unmanaged(slug),
        };
    }

    pub fn expand_unmanaged(&mut self, slug: Slug) {
        *self = SkillExpansion::Unmanaged(slug);
    }

    pub fn reconcile_finished(&mut self, done_seq: u64, snapshot: &AppSnapshot) {
        if let SkillExpansion::ImportingToCanonical { seq, slug } = self
            && done_seq >= *seq
        {
            let slug = slug.clone();
            if snapshot.skills.iter().any(|s| s.slug == slug) {
                *self = SkillExpansion::Canonical(slug);
            } else if snapshot.unmanaged.iter().any(|u| u.slug == slug) {
                *self = SkillExpansion::Unmanaged(slug);
            } else {
                *self = SkillExpansion::Collapsed;
            }
        }
    }

    pub fn abort_importing_on_disconnect(&mut self) {
        if let SkillExpansion::ImportingToCanonical { slug, .. } = self {
            *self = SkillExpansion::Unmanaged(slug.clone());
        }
    }
}

impl State {
    pub fn skill_toggle_display(&self, skill: &SkillCard, agent: AgentId) -> ToggleDisplayState {
        self.toggles.skill_display(skill, agent)
    }

    pub fn skill_enabled(&self, skill: &SkillCard, agent: AgentId) -> bool {
        self.skill_toggle_display(skill, agent).is_on()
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

    pub fn import_skill(&mut self, slug: Slug) {
        if !self.busy()
            && let Some(seq) = self.send(Command::ImportSkill { slug: slug.clone() })
        {
            if matches!(self.worker, WorkerConnection::Connected { .. }) {
                self.skill_expansion = SkillExpansion::ImportingToCanonical { seq, slug };
            } else {
                self.skill_expansion = SkillExpansion::Canonical(slug);
            }
        }
    }

    pub fn import_candidate(&mut self, slug: Slug, entry_path: PathBuf) {
        if !self.busy()
            && let Some(seq) = self.send(Command::ImportCandidate {
                slug: slug.clone(),
                entry_path,
            })
        {
            if matches!(self.worker, WorkerConnection::Connected { .. }) {
                self.skill_expansion = SkillExpansion::ImportingToCanonical { seq, slug };
            } else {
                self.skill_expansion = SkillExpansion::Canonical(slug);
            }
        }
    }
}

fn matches_query(q: &str, fields: &[&str]) -> bool {
    q.is_empty() || fields.iter().any(|f| f.to_lowercase().contains(q))
}
