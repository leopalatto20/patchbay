use patchbay_core::{AgentId, Slug};

use crate::snapshot::{SkillCard, UnmanagedCard, agent_index};
use crate::state::{ResourceToggle, State, StatusFilter};
use crate::worker::Command;

impl State {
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

    pub fn import_skill(&mut self, slug: Slug) {
        if !self.busy() {
            self.expanded = Some(format!("can:{slug}"));
            self.send(Command::ImportSkill { slug });
        }
    }
}

fn matches_query(q: &str, fields: &[&str]) -> bool {
    q.is_empty() || fields.iter().any(|f| f.to_lowercase().contains(q))
}
