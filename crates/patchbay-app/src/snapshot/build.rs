use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use patchbay_adapters::{
    ANTIGRAVITY_MAX_PROMPT_BYTES, DiscoveredSkill, DiscoveryDiagnosticKind, DiscoverySource,
    EntryLinkKind, GroupRelation, MANAGED_PROMPT_FILE_PREFIX, Ownership, SkillGroup,
    is_skill_entry_eligible, pick_preferred_skill_entry, render_single_file_prompts,
};
use patchbay_core::{
    AgentId, PathContext, ResourceKind, Slug, normalize_markdown_newlines,
    render_prompt_with_passthrough_frontmatter,
};

use crate::snapshot::review::{op_class, review_model};
use crate::snapshot::{
    AgentFlags, AgentStatus, AppSnapshot, BackupCard, BuildInput, ImportCandidate, OpClass,
    PromptBaselines, PromptCard, PromptTargets, SkillCard, SnapshotPhase, TargetState,
    UnmanagedCard, UnmanagedResolution, UnmanagedSteeringFile, agent_index,
};

const PREVIEW_MAX_LINES: usize = 14;
const PREVIEW_MAX_CHARS: usize = 1_200;

pub fn build_snapshot(input: &BuildInput<'_>, baselines: &mut PromptBaselines) -> AppSnapshot {
    let BuildInput {
        ctx,
        store,
        report,
        plan,
        plan_id,
        backups,
    } = *input;

    let installed: AgentFlags = AgentId::ALL.map(|agent| {
        report
            .agents
            .iter()
            .find(|a| a.agent == agent)
            .is_some_and(|a| a.installed)
    });

    let agents = AgentId::ALL
        .iter()
        .map(|&agent| AgentStatus {
            agent,
            installed: installed[agent_index(agent)],
            enabled_skills: store.skills_for(agent).count(),
            strategy: store.strategy_for(agent),
        })
        .collect();

    // Pending ops/conflicts by (agent, kind, slug).
    let mut pending: BTreeMap<(AgentId, ResourceKind, Option<Slug>), OpClass> = BTreeMap::new();
    for op in &plan.ops {
        pending.insert(
            (op.agent, op.resource_kind, op.slug.clone()),
            op_class(&op.kind),
        );
    }
    let conflicted: BTreeSet<(AgentId, ResourceKind, Option<Slug>)> = plan
        .conflicts
        .iter()
        .map(|c| (c.agent, c.resource_kind, c.slug.clone()))
        .collect();

    let skills = store
        .skills
        .iter()
        .map(|skill| {
            let enabled = AgentId::ALL.map(|a| skill.enabled.contains(&a));
            let mut dirty = [false; 3];
            let mut targets = [TargetState::Off; 3];
            for agent in AgentId::ALL {
                let i = agent_index(agent);
                let key = (agent, ResourceKind::Skill, Some(skill.slug().clone()));
                targets[i] = if conflicted.contains(&key) {
                    TargetState::Conflict
                } else if let Some(class) = pending.get(&key) {
                    match class {
                        OpClass::Create => TargetState::PendingCreate,
                        OpClass::Update => TargetState::PendingUpdate,
                        OpClass::Remove => TargetState::PendingRemove,
                    }
                } else if enabled[i] && !installed[i] {
                    TargetState::NotInstalled
                } else if enabled[i] {
                    TargetState::Synced
                } else {
                    TargetState::Off
                };
                dirty[i] = matches!(
                    targets[i],
                    TargetState::PendingCreate
                        | TargetState::PendingUpdate
                        | TargetState::PendingRemove
                        | TargetState::Conflict
                );
            }
            SkillCard {
                slug: skill.slug().clone(),
                name: skill.name().to_owned(),
                description: skill.description().to_owned(),
                canonical_dir: format!("{}/", tilde(ctx, skill.dir())),
                supporting_files: skill
                    .supporting_files
                    .iter()
                    .map(|p| p.display().to_string())
                    .collect(),
                enabled,
                dirty,
                targets,
                preview: preview_text(&skill.raw_markdown),
            }
        })
        .collect();

    // Single-file prompt baselines: refresh whenever the agent's file is clean.
    for agent in [AgentId::Antigravity, AgentId::OpenCode] {
        let key = (agent, ResourceKind::Prompt, None);
        if installed[agent_index(agent)]
            && !pending.contains_key(&key)
            && !conflicted.contains(&key)
            && let Some(slot) = baselines.slot_mut(agent)
        {
            slot.observe_clean(store.prompts_for(agent).map(|p| p.slug.clone()).collect());
        }
    }

    let prompts = store
        .prompts
        .iter()
        .enumerate()
        .map(|(position, prompt)| {
            let enabled = AgentId::ALL.map(|a| prompt.enabled.contains(&a));
            let mut dirty = [false; 3];
            for agent in AgentId::ALL {
                let i = agent_index(agent);
                dirty[i] = match agent {
                    AgentId::Kiro => {
                        let key = (agent, ResourceKind::Prompt, Some(prompt.slug.clone()));
                        pending.contains_key(&key) || conflicted.contains(&key)
                    }
                    _ => {
                        let key = (agent, ResourceKind::Prompt, None);
                        let file_pending =
                            pending.contains_key(&key) || conflicted.contains(&key);
                        baselines.slot(agent).is_some_and(|b| {
                            b.is_prompt_dirty(&prompt.slug, enabled[i], file_pending)
                        })
                    }
                };
            }
            let kiro_filename = format!("{MANAGED_PROMPT_FILE_PREFIX}{}.md", prompt.slug.as_str());
            let kiro_rendered =
                render_prompt_with_passthrough_frontmatter(&prompt.frontmatter_extra, &prompt.body)
                    .unwrap_or_else(|_| normalize_markdown_newlines(&prompt.body));
            PromptCard {
                slug: prompt.slug.clone(),
                title: prompt.title.clone(),
                position: position + 1,
                bytes: prompt.body.len(),
                body: prompt.body.clone(),
                raw_markdown: prompt.raw_markdown.clone(),
                kiro_filename,
                kiro_rendered,
                enabled,
                dirty,
            }
        })
        .collect();

    let ag_prompts: Vec<_> = store.prompts_for(AgentId::Antigravity).collect();
    let gemini_bytes = if ag_prompts.is_empty() {
        0
    } else {
        render_single_file_prompts(&ag_prompts).len()
    };

    let kiro_unmanaged = report
        .agents
        .iter()
        .find(|a| a.agent == AgentId::Kiro)
        .map(|kiro| {
            kiro.prompts
                .iter()
                .filter(|p| p.ownership == Ownership::Unmanaged)
                .map(|p| UnmanagedSteeringFile {
                    filename: p.raw_name.clone(),
                    path: tilde(ctx, &p.path),
                    bytes: p.byte_len.unwrap_or(0),
                })
                .collect()
        })
        .unwrap_or_default();

    let prompt_targets = PromptTargets {
        antigravity_path: tilde(ctx, &ctx.home_dir.join(".gemini/config/GEMINI.md")),
        opencode_path: tilde(ctx, &ctx.home_dir.join(".config/opencode/AGENTS.md")),
        kiro_dir: format!("{}/", tilde(ctx, &ctx.home_dir.join(".kiro/steering"))),
        kiro_unmanaged,
    };

    let canonical: BTreeSet<&Slug> = store.skills.iter().map(|s| s.slug()).collect();
    let unmanaged = report
        .skill_groups
        .iter()
        .filter(|g| !canonical.contains(&g.slug))
        .filter_map(|g| unmanaged_card(ctx, g))
        .collect();

    let backup_cards: Vec<BackupCard> = backups
        .iter()
        .map(|b| BackupCard {
            snapshot_id: b.snapshot_id.clone(),
            created_at_unix_secs: b.created_at_unix_secs,
            reason: b.reason.clone(),
            agents: b.agents.iter().copied().collect(),
            target_count: b.target_count,
        })
        .collect();

    AppSnapshot {
        phase: SnapshotPhase::Loaded,
        store_path: tilde(ctx, &ctx.patchbay_dir),
        agents,
        skills,
        unmanaged,
        prompts,
        prompt_targets,
        gemini_bytes,
        gemini_cap: ANTIGRAVITY_MAX_PROMPT_BYTES,
        review: review_model(ctx, store, plan, plan_id),
        latest_backup: backup_cards.first().map(|b| b.snapshot_id.clone()),
        backups: backup_cards,
    }
}

fn unmanaged_card(ctx: &PathContext, group: &SkillGroup) -> Option<UnmanagedCard> {
    let entries: Vec<&DiscoveredSkill> = group
        .entries
        .iter()
        .filter(|e| e.ownership == Ownership::Unmanaged)
        .collect();
    let first = *entries.first()?;

    let preferred = pick_preferred_skill_entry(&group.entries, false).unwrap_or(first);

    let diverged = group.relation == GroupRelation::Diverged;
    let importable = entries.iter().any(|e| is_skill_entry_eligible(e, false));

    let source_label = if entries
        .iter()
        .any(|e| e.source == DiscoverySource::SharedSkillsPool)
    {
        "~/.agents/skills".to_owned()
    } else {
        let names: BTreeSet<&'static str> = entries
            .iter()
            .filter_map(|e| match e.source {
                DiscoverySource::Agent(a) => Some(a.display_name()),
                DiscoverySource::SharedSkillsPool => None,
            })
            .collect();
        names.into_iter().collect::<Vec<_>>().join(" & ")
    };

    let mut diagnostics: Vec<String> = Vec::new();
    if diverged {
        diagnostics.push("Diverged copies".to_owned());
    }
    for entry in &entries {
        for d in &entry.diagnostics {
            let label = diagnostic_label(d.kind).to_owned();
            if !diagnostics.contains(&label) {
                diagnostics.push(label);
            }
        }
    }
    if !importable && diagnostics.is_empty() {
        diagnostics.push("Not importable".to_owned());
    }

    let resolution = if diverged {
        let mut seen = BTreeSet::new();
        let mut candidates = Vec::new();
        for entry in entries.iter().filter(|e| is_skill_entry_eligible(e, false)) {
            let hash = entry.content_hash.clone().unwrap_or_default();
            if !seen.insert(hash.clone()) {
                continue;
            }
            candidates.push(ImportCandidate {
                source_label: source_name(entry.source).to_owned(),
                path: tilde(ctx, &entry.path),
                entry_path: entry.path.clone(),
                hash: hash.chars().take(8).collect(),
            });
        }
        if candidates.is_empty() {
            UnmanagedResolution::DivergedNotImportable
        } else {
            UnmanagedResolution::DivergedChoice { candidates }
        }
    } else if importable {
        UnmanagedResolution::OneClick
    } else {
        UnmanagedResolution::NotImportable
    };

    let preview = preferred
        .canonical_dir
        .as_ref()
        .and_then(|dir| fs::read_to_string(dir.join("SKILL.md")).ok())
        .map(|raw| preview_text(&raw));

    Some(UnmanagedCard {
        slug: group.slug.clone(),
        name: preferred
            .parsed_name
            .clone()
            .unwrap_or_else(|| preferred.raw_name.clone()),
        description: preferred.description.clone(),
        source_label,
        observed: group.observed_agents().into_iter().collect(),
        path: tilde(ctx, &preferred.path),
        link_kind: link_kind_label(&preferred.link_kind).to_owned(),
        resolution,
        diagnostics,
        preview,
    })
}

fn diagnostic_label(kind: DiscoveryDiagnosticKind) -> &'static str {
    match kind {
        DiscoveryDiagnosticKind::BrokenSymlink => "Broken symlink",
        DiscoveryDiagnosticKind::CyclicSymlink => "Cyclic symlink",
        DiscoveryDiagnosticKind::ExternalSymlink => "External symlink",
        DiscoveryDiagnosticKind::MissingSkillMd => "Missing SKILL.md",
        DiscoveryDiagnosticKind::InvalidFrontmatter => "Invalid frontmatter",
        DiscoveryDiagnosticKind::NestedSymlink => "Nested symlink",
        DiscoveryDiagnosticKind::InvalidSlug => "Invalid name",
        DiscoveryDiagnosticKind::SizeLimitExceeded => "Over size limit",
        DiscoveryDiagnosticKind::OpenCodeSharedShadow => "Shadows ~/.agents/skills",
        DiscoveryDiagnosticKind::DivergedDuplicate => "Diverged copies",
        DiscoveryDiagnosticKind::IoError => "Read error",
    }
}

fn link_kind_label(kind: &EntryLinkKind) -> &'static str {
    match kind {
        EntryLinkKind::Direct => "Direct",
        EntryLinkKind::SymlinkToPatchbay { .. } => "Symlink to PatchBay",
        EntryLinkKind::SymlinkToSharedPool { .. } => "Symlink to ~/.agents/skills",
        EntryLinkKind::ExternalSymlink { .. } => "External symlink",
        EntryLinkKind::BrokenSymlink { .. } => "Broken symlink",
        EntryLinkKind::CyclicSymlink { .. } => "Cyclic symlink",
    }
}

fn source_name(source: DiscoverySource) -> &'static str {
    match source {
        DiscoverySource::Agent(agent) => agent.display_name(),
        DiscoverySource::SharedSkillsPool => "~/.agents/skills",
    }
}

/// Shortens `path` under the injected home directory to `~/...`.
pub fn tilde(ctx: &PathContext, path: &Path) -> String {
    match path.strip_prefix(&ctx.home_dir) {
        Ok(rest) if rest.as_os_str().is_empty() => "~".to_owned(),
        Ok(rest) => format!("~/{}", rest.display()),
        Err(_) => path.display().to_string(),
    }
}

fn preview_text(raw: &str) -> String {
    let mut out: String = raw
        .lines()
        .take(PREVIEW_MAX_LINES)
        .collect::<Vec<_>>()
        .join("\n");
    if out.chars().count() > PREVIEW_MAX_CHARS {
        out = out.chars().take(PREVIEW_MAX_CHARS).collect();
        out.push('…');
    } else if raw.lines().count() > PREVIEW_MAX_LINES {
        out.push_str("\n…");
    }
    out
}
