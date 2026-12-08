use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// Supported coding agents in PatchBay.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AgentId {
    Antigravity,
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
}

/// Configuration scope. MVP UI targets `Global`; `Project` is modeled up front to avoid rewrites.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Scope {
    Global,
    Project(PathBuf),
}

/// How an adapter materializes a skill directory in a target agent's config folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SyncStrategy {
    Symlink,
    Copy,
}

/// Injectable filesystem roots so adapters and sync logic can be tested without touching `$HOME`.
#[derive(Debug, Clone)]
pub struct PathContext {
    pub home_dir: PathBuf,
    pub patchbay_dir: PathBuf,
}

impl PathContext {
    pub fn from_home(home_dir: impl Into<PathBuf>) -> Self {
        let home_dir = home_dir.into();
        let patchbay_dir = home_dir.join(".config").join("patchbay");
        Self {
            home_dir,
            patchbay_dir,
        }
    }

    pub fn system_default() -> Option<Self> {
        std::env::var_os("HOME")
            .map(PathBuf::from)
            .map(Self::from_home)
    }

    pub fn shared_skills_dir(&self) -> PathBuf {
        self.home_dir.join(".agents").join("skills")
    }
}

/// Parsed metadata for a canonical PatchBay skill (`skills/<slug>/SKILL.md`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillMeta {
    pub slug: String,
    pub name: String,
    pub description: String,
    pub source_dir: PathBuf,
}

/// A composable global system prompt / rule module managed by PatchBay.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PromptModule {
    pub slug: String,
    pub title: String,
    pub order: u32,
    pub body: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_context_derives_expected_dirs() {
        let ctx = PathContext::from_home("/tmp/fake-home");
        assert_eq!(ctx.patchbay_dir, PathBuf::from("/tmp/fake-home/.config/patchbay"));
        assert_eq!(ctx.shared_skills_dir(), PathBuf::from("/tmp/fake-home/.agents/skills"));
    }
}
