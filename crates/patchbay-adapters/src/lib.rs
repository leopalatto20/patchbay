pub mod discovery;
pub mod fs_inspect;
pub mod import;
pub mod render;
pub mod slugify;

use std::path::PathBuf;

use patchbay_core::{AgentId, PatchbayStore, PathContext, Result as CoreResult, Scope, Slug};

pub use discovery::{
    AgentDiscovery, DiscoveredPrompt, DiscoveredSkill, DiscoveryDiagnostic,
    DiscoveryDiagnosticKind, DiscoveryReport, DiscoverySource, GroupRelation, PromptGroup,
    SkillGroup, SkillPresence, discover_all_with_managed,
};
pub use fs_inspect::{
    EntryLinkKind, InspectedPath, ManagedTargetSet, Ownership, SkillTreeScan, hash_file,
    inspect_path, scan_skill_tree,
};
pub use import::{
    ImportConflictPolicy, ImportEnablement, ImportError, ImportOptions, ImportOutcome,
    ImportReport, ImportSkipReason, ImportedItem, SkippedItem, enable_agents_for_skill_entry,
    import_discovered, import_prompt, import_skill, is_skill_entry_eligible,
    pick_preferred_skill_entry,
};
pub use render::{
    MANAGED_PROMPT_FILE_PREFIX, RenderOutput, plan_sync_for_store, render_adapter_targets,
    render_all_targets, render_single_file_prompts,
};
pub use slugify::normalize_slug;

use discovery::{inspect_prompt_file, scan_prompts_dir, scan_skills_dir};

/// Antigravity's documented per-file rule size cap (24 KB).
pub const ANTIGRAVITY_MAX_PROMPT_BYTES: usize = 24_000;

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

/// Contract implemented by each coding agent adapter.
pub trait AgentAdapter: Send + Sync {
    fn id(&self) -> AgentId;
    fn config_root(&self, ctx: &PathContext) -> PathBuf;
    fn skills_dir(&self, ctx: &PathContext) -> PathBuf;
    fn prompt_target(&self, ctx: &PathContext) -> PromptTarget;

    /// Discovers existing global prompt / rule files for this agent.
    fn discover_prompts(
        &self,
        ctx: &PathContext,
        managed: &ManagedTargetSet,
    ) -> (Vec<DiscoveredPrompt>, Vec<DiscoveryDiagnostic>) {
        match self.prompt_target(ctx) {
            PromptTarget::SingleFile { path, max_bytes } => {
                let raw_name = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("prompt.md")
                    .to_owned();
                let stem = path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("prompt");
                let default_slug = normalize_slug(&format!("{}-{stem}", self.id().as_str()));
                let prompts = inspect_prompt_file(
                    &path,
                    self.id(),
                    raw_name,
                    default_slug,
                    max_bytes,
                    ctx,
                    managed,
                )
                .into_iter()
                .collect();
                (prompts, Vec::new())
            }
            PromptTarget::Directory { dir } => {
                scan_prompts_dir(&dir, self.id(), None, None, ctx, managed)
            }
        }
    }

    /// Discovers skills and prompts for this agent without touching `$HOME`.
    fn discover(&self, ctx: &PathContext) -> AgentDiscovery {
        self.discover_with_managed(ctx, &ManagedTargetSet::new())
    }

    /// Discovers skills and prompts for this agent, classifying entries against `managed`.
    fn discover_with_managed(
        &self,
        ctx: &PathContext,
        managed: &ManagedTargetSet,
    ) -> AgentDiscovery {
        let config_root = self.config_root(ctx);
        let skills_dir = self.skills_dir(ctx);
        let prompt_target = self.prompt_target(ctx);
        let installed = config_root.exists();

        let (skills, mut warnings) =
            scan_skills_dir(&skills_dir, DiscoverySource::Agent(self.id()), ctx, managed);
        let (prompts, prompt_warnings) = self.discover_prompts(ctx, managed);
        warnings.extend(prompt_warnings);

        let mut discovered_skills: Vec<String> = skills
            .iter()
            .filter(|s| s.parsed_name.is_some())
            .map(|s| s.raw_name.clone())
            .collect();
        discovered_skills.sort();
        discovered_skills.dedup();

        AgentDiscovery {
            agent: self.id(),
            installed,
            config_root,
            skills_dir,
            prompt_target,
            discovered_skills,
            skills,
            prompts,
            warnings,
        }
    }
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
            max_bytes: Some(ANTIGRAVITY_MAX_PROMPT_BYTES),
        }
    }

    fn discover_prompts(
        &self,
        ctx: &PathContext,
        managed: &ManagedTargetSet,
    ) -> (Vec<DiscoveredPrompt>, Vec<DiscoveryDiagnostic>) {
        let root = self.config_root(ctx);
        let cap = Some(ANTIGRAVITY_MAX_PROMPT_BYTES);
        let mut prompts = Vec::new();

        if let Some(gemini) = inspect_prompt_file(
            &root.join("GEMINI.md"),
            self.id(),
            "GEMINI.md".to_owned(),
            Slug::new("antigravity-gemini").ok(),
            cap,
            ctx,
            managed,
        ) {
            prompts.push(gemini);
        }

        if let Some(agents) = inspect_prompt_file(
            &root.join("AGENTS.md"),
            self.id(),
            "AGENTS.md".to_owned(),
            Slug::new("antigravity-agents").ok(),
            cap,
            ctx,
            managed,
        ) {
            prompts.push(agents);
        }

        let (rule_prompts, warnings) = scan_prompts_dir(
            &root.join("rules"),
            self.id(),
            Some("rules"),
            cap,
            ctx,
            managed,
        );
        prompts.extend(rule_prompts);
        prompts.sort_by(|a, b| (&a.raw_name, &a.path).cmp(&(&b.raw_name, &b.path)));
        (prompts, warnings)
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

/// Runs full cross-agent discovery across all built-in adapters and `~/.agents/skills/`.
pub fn discover_all(ctx: &PathContext) -> DiscoveryReport {
    let adapters = builtin_adapters();
    discover_all_with_managed(&adapters, ctx, &ManagedTargetSet::new())
}

/// Runs full cross-agent discovery using PatchBay's persisted `manifest.toml` for `scope`
/// so manifest-tracked files and copied skill directories are classified as `Ownership::Managed`.
pub fn discover_all_for_store(
    store: &PatchbayStore,
    ctx: &PathContext,
    scope: &Scope,
) -> CoreResult<DiscoveryReport> {
    let manifest = store.load_manifest(scope)?;
    let managed = ManagedTargetSet::from_paths(manifest.managed_paths());
    let adapters = builtin_adapters();
    Ok(discover_all_with_managed(&adapters, ctx, &managed))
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
