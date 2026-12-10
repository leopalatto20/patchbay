use std::collections::BTreeMap;
use std::fmt;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::error::StoreDiagnostic;
use crate::prompt::PromptModule;
use crate::skill::Skill;

/// Kind of canonical resource managed by `PatchbayStore`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ResourceKind {
    Skill,
    Prompt,
}

impl fmt::Display for ResourceKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ResourceKind::Skill => f.write_str("skill"),
            ResourceKind::Prompt => f.write_str("prompt"),
        }
    }
}

/// Supported coding agents in PatchBay.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AgentId {
    Antigravity,
    #[serde(rename = "opencode")]
    OpenCode,
    Kiro,
}

impl AgentId {
    pub const ALL: [AgentId; 3] = [AgentId::Antigravity, AgentId::OpenCode, AgentId::Kiro];

    pub fn display_name(self) -> &'static str {
        match self {
            AgentId::Antigravity => "Antigravity",
            AgentId::OpenCode => "OpenCode",
            AgentId::Kiro => "Kiro",
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            AgentId::Antigravity => "antigravity",
            AgentId::OpenCode => "opencode",
            AgentId::Kiro => "kiro",
        }
    }
}

/// Configuration scope. MVP UI targets `Global`; `Project` is modeled up front to avoid rewrites.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Scope {
    Global,
    Project(PathBuf),
}

/// How an adapter materializes a skill directory in a target agent's config folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SyncStrategy {
    #[default]
    Symlink,
    Copy,
}

/// Conflict policy for skill tree creation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OnConflict {
    Fail,
    Replace,
}

/// Store-wide per-agent settings persisted in `config.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct AgentSettings {
    pub skill_strategy: SyncStrategy,
}

/// Store-wide settings persisted in `config.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct StoreSettings {
    pub agents: BTreeMap<AgentId, AgentSettings>,
}

impl StoreSettings {
    pub fn strategy_for(&self, agent: AgentId) -> SyncStrategy {
        self.agents
            .get(&agent)
            .map(|cfg| cfg.skill_strategy)
            .unwrap_or_default()
    }

    pub fn set_strategy(&mut self, agent: AgentId, strategy: SyncStrategy) {
        self.agents.entry(agent).or_default().skill_strategy = strategy;
    }
}

/// Immutable snapshot of a single scope's canonical store state, suitable for sending
/// across threads from a background worker to the Rune UI or sync planner.
///
/// For `Scope::Project`, this contains only that project's resources (no merging or
/// shadowing with `Scope::Global`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoreSnapshot {
    pub scope: Scope,
    pub root: PathBuf,
    pub skills: Vec<Skill>,
    pub prompts: Vec<PromptModule>,
    pub settings: StoreSettings,
    pub diagnostics: Vec<StoreDiagnostic>,
}

impl StoreSnapshot {
    /// Returns all skills enabled for `agent`, sorted deterministically by slug.
    pub fn skills_for(&self, agent: AgentId) -> impl Iterator<Item = &Skill> {
        self.skills
            .iter()
            .filter(move |skill| skill.enabled.contains(&agent))
    }

    /// Returns all prompt modules enabled for `agent`, sorted deterministically by `(order, slug)`.
    pub fn prompts_for(&self, agent: AgentId) -> impl Iterator<Item = &PromptModule> {
        self.prompts
            .iter()
            .filter(move |prompt| prompt.enabled.contains(&agent))
    }

    /// Returns the configured skill sync strategy for `agent` (defaults to `SyncStrategy::Symlink`).
    pub fn strategy_for(&self, agent: AgentId) -> SyncStrategy {
        self.settings.strategy_for(agent)
    }
}
