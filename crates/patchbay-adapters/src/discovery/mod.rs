mod grouping;
mod scan;
mod types;

use std::collections::BTreeSet;

use patchbay_core::{PatchbayStore, PathContext, Result as CoreResult, Scope, Slug};

use crate::adapters::{AgentAdapter, builtin_adapters};
use crate::fs_inspect::ManagedTargetSet;

pub(crate) use scan::{ScanCtx, inspect_prompt_file, scan_prompts_dir, scan_skills_dir};
pub use types::{
    AgentDiscovery, DiscoveredPrompt, DiscoveredSkill, DiscoveryDiagnostic,
    DiscoveryDiagnosticKind, DiscoveryReport, DiscoverySource, GroupRelation, Importability,
    PromptGroup, SkillGroup, SkillPresence,
};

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

/// Runs full cross-agent discovery across all `adapters` and the shared `~/.agents/skills/` pool.
pub fn discover_all_with_managed(
    adapters: &[Box<dyn AgentAdapter>],
    ctx: &PathContext,
    managed: &ManagedTargetSet,
) -> DiscoveryReport {
    let shared_skills_dir = ctx.shared_skills_dir();
    let (shared_skills, mut diagnostics) = scan_skills_dir(
        &shared_skills_dir,
        DiscoverySource::SharedSkillsPool,
        ScanCtx::new(ctx, managed),
    );

    let mut agents: Vec<AgentDiscovery> = adapters
        .iter()
        .map(|adapter| adapter.discover_with_managed(ctx, managed))
        .collect();

    let mut shared_shadow_slugs: BTreeSet<Slug> = BTreeSet::new();

    // Agents that implicitly scan `~/.agents/skills/` (e.g., OpenCode) inherit importable
    // shared-pool entries and emit shadow diagnostics when a local entry collides by slug.
    for (adapter, discovery) in adapters.iter().zip(agents.iter_mut()) {
        if !adapter.scans_shared_skills_pool() || !discovery.installed {
            continue;
        }
        integrate_shared_skills_pool(
            discovery,
            &shared_skills,
            &mut shared_shadow_slugs,
            &mut diagnostics,
        );
    }

    let skill_groups =
        grouping::build_skill_groups(&shared_skills, &agents, &shared_shadow_slugs, &mut diagnostics);
    let prompt_groups = grouping::build_prompt_groups(&agents, &mut diagnostics);

    diagnostics.sort_by(|a, b| (&a.path, a.kind, &a.message).cmp(&(&b.path, b.kind, &b.message)));
    diagnostics.dedup();

    DiscoveryReport {
        shared_skills_dir,
        shared_skills,
        agents,
        skill_groups,
        prompt_groups,
        diagnostics,
    }
}

fn integrate_shared_skills_pool(
    discovery: &mut AgentDiscovery,
    shared_skills: &[DiscoveredSkill],
    shared_shadow_slugs: &mut BTreeSet<Slug>,
    diagnostics: &mut Vec<DiscoveryDiagnostic>,
) {
    // Snapshot explicit local skills before adding implicit entries so two shared skills
    // normalizing to the same slug cannot trigger a false shadow warning.
    let explicit_skills: Vec<DiscoveredSkill> = discovery.skills.clone();
    let agent = discovery.agent;

    for shared in shared_skills {
        let Some(shared_slug) = shared.suggested_slug.as_ref() else {
            continue;
        };

        let explicit_match = explicit_skills
            .iter()
            .find(|s| s.suggested_slug.as_ref() == Some(shared_slug));

        if let Some(explicit) = explicit_match {
            shared_shadow_slugs.insert(shared_slug.clone());
            let detail = if explicit.canonical_dir == shared.canonical_dir {
                "points to the same ~/.agents/skills/ target (redundant symlink/shadow)"
            } else if explicit.content_hash.is_some()
                && explicit.content_hash == shared.content_hash
            {
                "duplicates identical content already visible via ~/.agents/skills/"
            } else {
                "shadows a different version of the same skill in ~/.agents/skills/"
            };
            diagnostics.push(DiscoveryDiagnostic {
                kind: DiscoveryDiagnosticKind::OpenCodeSharedShadow,
                path: explicit.path.clone(),
                message: format!(
                    "{} already sees skill `{shared_slug}` via ~/.agents/skills/; local entry {detail}",
                    agent.display_name()
                ),
            });
        } else if shared.is_importable() {
            let mut implicit = shared.clone();
            implicit.source = DiscoverySource::Agent(agent);
            implicit.presence = SkillPresence::ImplicitSharedPool;
            discovery.skills.push(implicit);
            if !discovery.discovered_skills.contains(&shared.raw_name) {
                discovery.discovered_skills.push(shared.raw_name.clone());
            }
        }
    }

    discovery
        .skills
        .sort_by(|a, b| (&a.raw_name, &a.path, a.presence).cmp(&(&b.raw_name, &b.path, b.presence)));
    discovery.discovered_skills.sort();
    discovery.discovered_skills.dedup();
}
