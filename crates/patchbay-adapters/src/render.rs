use std::fs;
use std::path::{Path, PathBuf};

use patchbay_core::{
    AgentId, DesiredPayload, DesiredTarget, PathContext, PatchbayStore, PlanOptions, PromptModule,
    ResourceKind, Result as CoreResult, Scope, StoreError, StoreSnapshot, SyncPlan, SyncStrategy,
    SyncWarning, SyncWarningKind, hash_dir_tree, normalize_markdown_newlines, plan_sync,
    render_prompt_with_passthrough_frontmatter,
};

use crate::{AgentAdapter, PromptTarget, builtin_adapters};

/// Filename prefix for PatchBay-managed files inside multi-file prompt directories (e.g. Kiro steering).
pub const MANAGED_PROMPT_FILE_PREFIX: &str = "patchbay-";

/// Output of rendering desired sync targets for one or more agents.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RenderOutput {
    pub targets: Vec<DesiredTarget>,
    pub warnings: Vec<SyncWarning>,
}

/// Renders all desired targets (skills and global prompts) for a single `adapter`.
///
/// Only manages installed agents: if `adapter.config_root(ctx)` does not exist on disk,
/// no targets are emitted (and a `SyncWarningKind::AgentNotInstalled` warning is recorded
/// if any skills or prompts are enabled for that agent).
pub fn render_adapter_targets(
    adapter: &dyn AgentAdapter,
    snapshot: &StoreSnapshot,
    ctx: &PathContext,
) -> CoreResult<RenderOutput> {
    let agent = adapter.id();
    let config_root = adapter.config_root(ctx);
    let enabled_skills: Vec<_> = snapshot.skills_for(agent).collect();
    let enabled_prompts: Vec<_> = snapshot.prompts_for(agent).collect();

    let mut out = RenderOutput::default();

    if !config_root.exists() {
        if !enabled_skills.is_empty() || !enabled_prompts.is_empty() {
            out.warnings.push(SyncWarning {
                agent,
                kind: SyncWarningKind::AgentNotInstalled,
                path: config_root,
                message: format!(
                    "{} config directory does not exist; skipping {} enabled skill(s) and {} enabled prompt(s)",
                    agent.display_name(),
                    enabled_skills.len(),
                    enabled_prompts.len()
                ),
            });
        }
        return Ok(out);
    }

    // 1. Render skills.
    let skills_dir = adapter.skills_dir(ctx);
    let strategy = snapshot.strategy_for(agent);
    let shared_skills_dir = ctx.shared_skills_dir();

    if !enabled_skills.is_empty() {
        warn_if_symlinked_ancestor(agent, &config_root, &skills_dir, &mut out.warnings);
    }

    for skill in enabled_skills {
        let slug = skill.slug();
        let target_path = skills_dir.join(slug.as_str());

        if adapter.scans_shared_skills_pool() && shared_skills_dir.join(slug.as_str()).exists() {
            out.warnings.push(SyncWarning {
                agent,
                kind: SyncWarningKind::OpenCodeSharedShadow,
                path: target_path.clone(),
                message: format!(
                    "{} already scans `~/.agents/skills/{slug}`; syncing a local entry may shadow or duplicate it",
                    agent.display_name()
                ),
            });
        }

        let payload = match strategy {
            SyncStrategy::Symlink => DesiredPayload::SkillSymlink {
                source_dir: skill.dir().clone(),
            },
            SyncStrategy::Copy => {
                let (content_hash, _) = hash_dir_tree(skill.dir())?;
                DesiredPayload::SkillDirCopy {
                    source_dir: skill.dir().clone(),
                    content_hash,
                }
            }
        };

        out.targets.push(DesiredTarget {
            agent,
            resource_kind: ResourceKind::Skill,
            slug: Some(slug.clone()),
            target_path,
            payload,
        });
    }

    // 2. Render global system prompts / rules.
    match adapter.prompt_target(ctx) {
        PromptTarget::SingleFile { path, max_bytes } => {
            if !enabled_prompts.is_empty() {
                let rendered = render_single_file_prompts(&enabled_prompts);
                if let Some(limit) = max_bytes
                    && rendered.len() > limit
                {
                    out.warnings.push(SyncWarning {
                        agent,
                        kind: SyncWarningKind::SizeLimitExceeded,
                        path: path.clone(),
                        message: format!(
                            "rendered prompt is {} bytes, exceeding {}'s {limit}-byte cap (not truncated)",
                            rendered.len(),
                            agent.display_name()
                        ),
                    });
                }

                out.targets.push(DesiredTarget {
                    agent,
                    resource_kind: ResourceKind::Prompt,
                    slug: None,
                    target_path: path,
                    payload: DesiredPayload::file(rendered.into_bytes()),
                });
            }
        }
        PromptTarget::Directory { dir } => {
            if !enabled_prompts.is_empty() {
                warn_if_symlinked_ancestor(agent, &config_root, &dir, &mut out.warnings);
            }
            for prompt in enabled_prompts {
                let file_name = format!("{MANAGED_PROMPT_FILE_PREFIX}{}.md", prompt.slug.as_str());
                let target_path: PathBuf = dir.join(file_name);
                let rendered = render_prompt_with_passthrough_frontmatter(
                    &prompt.frontmatter_extra,
                    &prompt.body,
                )
                .map_err(|source| StoreError::InvalidPrompt {
                    path: prompt.source_path.clone(),
                    source,
                })?;
                out.targets.push(DesiredTarget {
                    agent,
                    resource_kind: ResourceKind::Prompt,
                    slug: Some(prompt.slug.clone()),
                    target_path,
                    payload: DesiredPayload::file(rendered.into_bytes()),
                });
            }
        }
    }

    Ok(out)
}

fn warn_if_symlinked_ancestor(
    agent: AgentId,
    config_root: &Path,
    target_dir: &Path,
    warnings: &mut Vec<SyncWarning>,
) {
    let Ok(rel) = target_dir.strip_prefix(config_root) else {
        return;
    };
    let mut cur = config_root.to_path_buf();
    for comp in rel.components() {
        cur.push(comp);
        if let Ok(meta) = fs::symlink_metadata(&cur)
            && meta.file_type().is_symlink()
        {
            warnings.push(SyncWarning {
                agent,
                kind: SyncWarningKind::SymlinkedParentDir,
                path: cur,
                message: format!(
                    "target directory inside {} is a symlink; synced entries will land in its link target",
                    agent.display_name()
                ),
            });
            break;
        }
    }
}

/// Concatenates enabled prompt module bodies cleanly with blank lines (no HTML comments
/// that would consume context tokens or count against size caps).
pub fn render_single_file_prompts(prompts: &[&PromptModule]) -> String {
    let sections: Vec<String> = prompts
        .iter()
        .map(|p| normalize_markdown_newlines(&p.body))
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .collect();

    if sections.is_empty() {
        return String::new();
    }

    let mut joined = sections.join("\n\n");
    joined.push('\n');
    joined
}

/// Renders desired targets across all `adapters` filtered by `options.includes_agent`.
pub fn render_all_targets(
    adapters: &[Box<dyn AgentAdapter>],
    snapshot: &StoreSnapshot,
    ctx: &PathContext,
    options: &PlanOptions,
) -> CoreResult<RenderOutput> {
    let mut combined = RenderOutput::default();
    for adapter in adapters {
        if !options.includes_agent(adapter.id()) {
            continue;
        }
        let rendered = render_adapter_targets(adapter.as_ref(), snapshot, ctx)?;
        combined.targets.extend(rendered.targets);
        combined.warnings.extend(rendered.warnings);
    }
    Ok(combined)
}

/// Convenience entrypoint: loads the store snapshot + sync manifest for `scope`, renders
/// desired targets across all built-in adapters, and computes a deterministic [`SyncPlan`].
pub fn plan_sync_for_store(
    store: &PatchbayStore,
    ctx: &PathContext,
    scope: &Scope,
    options: &PlanOptions,
) -> CoreResult<SyncPlan> {
    let snapshot = store.snapshot(scope)?;
    let manifest = store.load_manifest(scope)?;
    let adapters = builtin_adapters();
    let rendered = render_all_targets(&adapters, &snapshot, ctx, options)?;
    plan_sync(
        scope.clone(),
        &rendered.targets,
        &manifest,
        rendered.warnings,
        options,
    )
}
