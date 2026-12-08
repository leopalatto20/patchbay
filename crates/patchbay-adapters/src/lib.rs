use std::path::PathBuf;

use patchbay_core::{AgentId, PathContext};

/// Whether an agent renders global system prompts into a single file or a directory of files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PromptTarget {
    SingleFile {
        path: PathBuf,
        max_bytes: Option<usize>,
    },
    Directory {
        dir: PathBuf,
    },
}

/// Summary of what an adapter discovered on disk for a given agent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentDiscovery {
    pub agent: AgentId,
    pub installed: bool,
    pub config_root: PathBuf,
    pub skills_dir: PathBuf,
    pub prompt_target: PromptTarget,
    pub discovered_skills: Vec<String>,
}

/// Contract implemented by each coding agent adapter.
pub trait AgentAdapter: Send + Sync {
    fn id(&self) -> AgentId;
    fn config_root(&self, ctx: &PathContext) -> PathBuf;
    fn skills_dir(&self, ctx: &PathContext) -> PathBuf;
    fn prompt_target(&self, ctx: &PathContext) -> PromptTarget;

    fn discover(&self, ctx: &PathContext) -> AgentDiscovery {
        let config_root = self.config_root(ctx);
        let skills_dir = self.skills_dir(ctx);
        let prompt_target = self.prompt_target(ctx);
        let installed = config_root.exists();
        let discovered_skills = list_skill_slugs(&skills_dir);

        AgentDiscovery {
            agent: self.id(),
            installed,
            config_root,
            skills_dir,
            prompt_target,
            discovered_skills,
        }
    }
}

fn list_skill_slugs(skills_dir: &PathBuf) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(skills_dir) else {
        return Vec::new();
    };
    let mut slugs: Vec<String> = entries
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            if path.join("SKILL.md").is_file() {
                entry.file_name().into_string().ok()
            } else {
                None
            }
        })
        .collect();
    slugs.sort();
    slugs
}

pub struct AntigravityAdapter;

impl AgentAdapter for AntigravityAdapter {
    fn id(&self) -> AgentId {
        AgentId::Antigravity
    }

    fn config_root(&self, ctx: &PathContext) -> PathBuf {
        ctx.home_dir.join(".gemini").join("config")
    }

    fn skills_dir(&self, ctx: &PathContext) -> PathBuf {
        self.config_root(ctx).join("skills")
    }

    fn prompt_target(&self, ctx: &PathContext) -> PromptTarget {
        PromptTarget::SingleFile {
            path: self.config_root(ctx).join("GEMINI.md"),
            max_bytes: Some(24_000),
        }
    }
}

pub struct OpenCodeAdapter;

impl AgentAdapter for OpenCodeAdapter {
    fn id(&self) -> AgentId {
        AgentId::OpenCode
    }

    fn config_root(&self, ctx: &PathContext) -> PathBuf {
        ctx.home_dir.join(".config").join("opencode")
    }

    fn skills_dir(&self, ctx: &PathContext) -> PathBuf {
        self.config_root(ctx).join("skills")
    }

    fn prompt_target(&self, ctx: &PathContext) -> PromptTarget {
        PromptTarget::SingleFile {
            path: self.config_root(ctx).join("AGENTS.md"),
            max_bytes: None,
        }
    }
}

pub struct KiroAdapter;

impl AgentAdapter for KiroAdapter {
    fn id(&self) -> AgentId {
        AgentId::Kiro
    }

    fn config_root(&self, ctx: &PathContext) -> PathBuf {
        ctx.home_dir.join(".kiro")
    }

    fn skills_dir(&self, ctx: &PathContext) -> PathBuf {
        self.config_root(ctx).join("skills")
    }

    fn prompt_target(&self, ctx: &PathContext) -> PromptTarget {
        PromptTarget::Directory {
            dir: self.config_root(ctx).join("steering"),
        }
    }
}

/// Returns all MVP adapters in deterministic display order.
pub fn builtin_adapters() -> Vec<Box<dyn AgentAdapter>> {
    vec![
        Box::new(AntigravityAdapter),
        Box::new(OpenCodeAdapter),
        Box::new(KiroAdapter),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adapters_resolve_expected_paths_under_fake_home() {
        let ctx = PathContext::from_home("/tmp/patchbay-test-home");
        let agy = AntigravityAdapter;
        let oc = OpenCodeAdapter;
        let kiro = KiroAdapter;

        assert_eq!(
            agy.skills_dir(&ctx),
            PathBuf::from("/tmp/patchbay-test-home/.gemini/config/skills")
        );
        assert_eq!(
            oc.prompt_target(&ctx),
            PromptTarget::SingleFile {
                path: PathBuf::from("/tmp/patchbay-test-home/.config/opencode/AGENTS.md"),
                max_bytes: None,
            }
        );
        assert_eq!(
            kiro.prompt_target(&ctx),
            PromptTarget::Directory {
                dir: PathBuf::from("/tmp/patchbay-test-home/.kiro/steering"),
            }
        );
    }
}
