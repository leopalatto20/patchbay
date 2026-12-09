//! Immutable, UI-ready snapshot built on the background worker from `patchbay-core` and
//! `patchbay-adapters` results. Views only read these types; they never touch the filesystem.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use patchbay_adapters::{
    ANTIGRAVITY_MAX_PROMPT_BYTES, DiscoveredSkill, DiscoveryDiagnosticKind, DiscoveryReport,
    DiscoverySource, EntryLinkKind, GroupRelation, Ownership, SkillGroup, is_skill_entry_eligible,
    pick_preferred_skill_entry, render_single_file_prompts,
};
use patchbay_core::{
    AgentId, DiffLineKind, PathContext, ResourceKind, Slug, StoreSnapshot, SyncBackupSummary,
    SyncOpKind, SyncPlan, SyncStrategy, TargetDiff,
};

const PREVIEW_MAX_LINES: usize = 14;
const PREVIEW_MAX_CHARS: usize = 1_200;
const DIFF_MAX_LINES: usize = 80;

/// Stable index of an agent inside per-agent arrays (`[T; 3]`).
pub fn agent_index(agent: AgentId) -> usize {
    match agent {
        AgentId::Antigravity => 0,
        AgentId::OpenCode => 1,
        AgentId::Kiro => 2,
    }
}

/// Short label used on toggle pills and filters.
pub fn agent_short(agent: AgentId) -> &'static str {
    match agent {
        AgentId::Antigravity => "AG",
        AgentId::OpenCode => "OC",
        AgentId::Kiro => "Kiro",
    }
}

/// Per-agent enabled flags in `AgentId::ALL` order.
pub type AgentFlags = [bool; 3];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentStatus {
    pub agent: AgentId,
    pub installed: bool,
    pub enabled_skills: usize,
    pub strategy: SyncStrategy,
}

/// Sync state of one canonical resource for one agent target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetState {
    Synced,
    Off,
    PendingCreate,
    PendingUpdate,
    PendingRemove,
    Conflict,
    NotInstalled,
}

impl TargetState {
    pub fn label(self) -> &'static str {
        match self {
            TargetState::Synced => "synced",
            TargetState::Off => "off",
            TargetState::PendingCreate => "pending create",
            TargetState::PendingUpdate => "pending update",
            TargetState::PendingRemove => "pending remove",
            TargetState::Conflict => "conflict",
            TargetState::NotInstalled => "not installed",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillCard {
    pub slug: Slug,
    pub name: String,
    pub description: String,
    pub canonical_dir: String,
    pub supporting_files: Vec<String>,
    pub enabled: AgentFlags,
    pub dirty: AgentFlags,
    pub targets: [TargetState; 3],
    pub preview: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportCandidate {
    pub source_label: String,
    pub path: String,
    pub entry_path: PathBuf,
    pub hash: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnmanagedCard {
    pub slug: Slug,
    pub name: String,
    pub description: Option<String>,
    pub source_label: String,
    pub observed: Vec<AgentId>,
    pub path: String,
    pub link_kind: String,
    pub diverged: bool,
    /// True when at least one copy can be imported (manually for diverged groups).
    pub importable: bool,
    /// True when the single "Import" button can import this skill without a choice.
    pub one_click: bool,
    pub diagnostics: Vec<String>,
    pub candidates: Vec<ImportCandidate>,
    pub preview: Option<String>,
}

impl UnmanagedCard {
    pub fn has_issue(&self) -> bool {
        self.diverged || !self.importable || !self.diagnostics.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptCard {
    pub slug: Slug,
    pub title: String,
    pub position: usize,
    pub bytes: usize,
    pub enabled: AgentFlags,
    pub dirty: AgentFlags,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpClass {
    Create,
    Update,
    Remove,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffKind {
    Context,
    Add,
    Del,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffRow {
    pub kind: DiffKind,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpRow {
    pub key: String,
    pub tag: &'static str,
    pub class: OpClass,
    pub agent: AgentId,
    pub path: String,
    pub note: Option<&'static str>,
    pub diff: Vec<DiffRow>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConflictRow {
    pub key: String,
    pub agent: AgentId,
    pub path: String,
    pub target_path: PathBuf,
    pub message: String,
    pub adoptable: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReviewModel {
    pub plan_id: u64,
    pub ops: Vec<OpRow>,
    pub conflicts: Vec<ConflictRow>,
    pub warnings: Vec<String>,
    pub creates: usize,
    pub updates: usize,
    pub removes: usize,
    pub unchanged: usize,
}

impl ReviewModel {
    /// Pending entries shown on the sidebar badge and CTA buttons.
    pub fn pending(&self) -> usize {
        self.ops.len() + self.conflicts.len()
    }
}

/// Everything the UI renders, produced off the UI thread.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AppSnapshot {
    pub loaded: bool,
    pub store_path: String,
    pub agents: Vec<AgentStatus>,
    pub skills: Vec<SkillCard>,
    pub unmanaged: Vec<UnmanagedCard>,
    pub prompts: Vec<PromptCard>,
    pub gemini_bytes: usize,
    pub gemini_cap: usize,
    pub review: ReviewModel,
    pub latest_backup: Option<String>,
}

impl AppSnapshot {
    pub fn agent(&self, agent: AgentId) -> Option<&AgentStatus> {
        self.agents.iter().find(|a| a.agent == agent)
    }

    pub fn one_click_imports(&self) -> usize {
        self.unmanaged.iter().filter(|u| u.one_click).count()
    }
}

/// Last-synced enablement of single-file prompt targets (Antigravity, OpenCode), recorded by the
/// worker whenever that agent's rendered file has no pending change. Used for dirty pips, since
/// a single aggregated file can't attribute a pending op to one prompt module.
pub type PromptBaseline = BTreeMap<AgentId, BTreeSet<Slug>>;

/// Inputs gathered by the worker for one snapshot.
pub struct BuildInput<'a> {
    pub ctx: &'a PathContext,
    pub store: &'a StoreSnapshot,
    pub report: &'a DiscoveryReport,
    pub plan: &'a SyncPlan,
    pub plan_id: u64,
    pub backups: &'a [SyncBackupSummary],
}

pub fn build_snapshot(input: &BuildInput<'_>, baseline: &mut PromptBaseline) -> AppSnapshot {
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
        {
            baseline.insert(
                agent,
                store.prompts_for(agent).map(|p| p.slug.clone()).collect(),
            );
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
                        let file_pending = pending.contains_key(&key) || conflicted.contains(&key);
                        match baseline.get(&agent) {
                            Some(set) => file_pending && set.contains(&prompt.slug) != enabled[i],
                            None => file_pending && enabled[i],
                        }
                    }
                };
            }
            PromptCard {
                slug: prompt.slug.clone(),
                title: prompt.title.clone(),
                position: position + 1,
                bytes: prompt.body.len(),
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

    let canonical: BTreeSet<&Slug> = store.skills.iter().map(|s| s.slug()).collect();
    let unmanaged = report
        .skill_groups
        .iter()
        .filter(|g| !canonical.contains(&g.slug))
        .filter_map(|g| unmanaged_card(ctx, g))
        .collect();

    AppSnapshot {
        loaded: true,
        store_path: tilde(ctx, &ctx.patchbay_dir),
        agents,
        skills,
        unmanaged,
        prompts,
        gemini_bytes,
        gemini_cap: ANTIGRAVITY_MAX_PROMPT_BYTES,
        review: review_model(ctx, store, plan, plan_id),
        latest_backup: backups.first().map(|b| b.snapshot_id.clone()),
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

    let mut candidates: Vec<ImportCandidate> = Vec::new();
    if diverged {
        let mut seen = BTreeSet::new();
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
    }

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
        diverged,
        importable,
        one_click: importable && !diverged,
        diagnostics,
        candidates,
        preview,
    })
}

fn review_model(
    ctx: &PathContext,
    store: &StoreSnapshot,
    plan: &SyncPlan,
    plan_id: u64,
) -> ReviewModel {
    let mut model = ReviewModel {
        plan_id,
        unchanged: plan.unchanged_count,
        ..ReviewModel::default()
    };
    for op in &plan.ops {
        let class = op_class(&op.kind);
        match class {
            OpClass::Create => model.creates += 1,
            OpClass::Update => model.updates += 1,
            OpClass::Remove => model.removes += 1,
        }
        let note = if op.adopts_unmanaged {
            Some("adopts existing")
        } else if op.drifted {
            Some("drifted")
        } else {
            None
        };
        model.ops.push(OpRow {
            key: row_key(ctx, op.agent, &op.target_path),
            tag: op_tag(&op.kind),
            class,
            agent: op.agent,
            path: tilde(ctx, &op.target_path),
            note,
            diff: diff_rows(ctx, &op.diff),
        });
    }
    for conflict in &plan.conflicts {
        model.conflicts.push(ConflictRow {
            key: row_key(ctx, conflict.agent, &conflict.target_path),
            agent: conflict.agent,
            path: tilde(ctx, &conflict.target_path),
            target_path: conflict.target_path.clone(),
            message: conflict.message.clone(),
            adoptable: conflict.kind == patchbay_core::ConflictKind::UnmanagedExists,
        });
    }
    model.warnings = plan.warnings.iter().map(|w| w.message.clone()).collect();
    model
        .warnings
        .extend(store.diagnostics.iter().map(|d| d.message.clone()));
    model
}

/// Stable element key for a target row (no `/`, which Rune reads as a key path separator).
fn row_key(ctx: &PathContext, agent: AgentId, path: &Path) -> String {
    format!("{}:{}", agent.as_str(), tilde(ctx, path).replace('/', "_"))
}

fn op_class(kind: &SyncOpKind) -> OpClass {
    match kind {
        SyncOpKind::CreateFile { .. }
        | SyncOpKind::CreateSymlink { .. }
        | SyncOpKind::CreateDirCopy { .. } => OpClass::Create,
        SyncOpKind::RemoveFile { .. }
        | SyncOpKind::RemoveSymlink { .. }
        | SyncOpKind::RemoveDirCopy { .. } => OpClass::Remove,
        SyncOpKind::UpdateFile { .. }
        | SyncOpKind::UpdateSymlink { .. }
        | SyncOpKind::UpdateDirCopy { .. }
        | SyncOpKind::ReplaceEntry { .. } => OpClass::Update,
    }
}

fn op_tag(kind: &SyncOpKind) -> &'static str {
    match kind {
        SyncOpKind::CreateFile { .. } => "CREATE FILE",
        SyncOpKind::UpdateFile { .. } => "UPDATE FILE",
        SyncOpKind::RemoveFile { .. } => "REMOVE FILE",
        SyncOpKind::CreateSymlink { .. } => "CREATE SYMLINK",
        SyncOpKind::UpdateSymlink { .. } => "UPDATE SYMLINK",
        SyncOpKind::RemoveSymlink { .. } => "REMOVE SYMLINK",
        SyncOpKind::CreateDirCopy { .. } => "CREATE COPY",
        SyncOpKind::UpdateDirCopy { .. } => "UPDATE COPY",
        SyncOpKind::RemoveDirCopy { .. } => "REMOVE COPY",
        SyncOpKind::ReplaceEntry { .. } => "REPLACE",
    }
}

fn diff_rows(ctx: &PathContext, diff: &TargetDiff) -> Vec<DiffRow> {
    let row = |kind, text: String| DiffRow { kind, text };
    let mut rows = Vec::new();
    match diff {
        TargetDiff::File(file) => push_file_diff(&mut rows, file),
        TargetDiff::Symlink {
            path,
            old_target,
            new_target,
        } => {
            rows.push(row(
                DiffKind::Context,
                format!("target: {}", tilde(ctx, path)),
            ));
            if let Some(old) = old_target {
                rows.push(row(
                    DiffKind::Del,
                    format!("- symlink -> {}", tilde(ctx, old)),
                ));
            }
            if let Some(new) = new_target {
                rows.push(row(
                    DiffKind::Add,
                    format!("+ symlink -> {}", tilde(ctx, new)),
                ));
            }
        }
        TargetDiff::DirCopy {
            path,
            added_files,
            removed_files,
            modified_files,
            skill_md_diff,
        } => {
            rows.push(row(
                DiffKind::Context,
                format!("target: {}", tilde(ctx, path)),
            ));
            for f in added_files {
                rows.push(row(DiffKind::Add, format!("+ {}", f.display())));
            }
            for f in removed_files {
                rows.push(row(DiffKind::Del, format!("- {}", f.display())));
            }
            for f in modified_files {
                rows.push(row(DiffKind::Context, format!("~ {}", f.display())));
            }
            if let Some(file) = skill_md_diff {
                push_file_diff(&mut rows, file);
            }
        }
        TargetDiff::Summary { description, .. } => {
            rows.push(row(DiffKind::Context, description.clone()));
        }
    }
    if rows.len() > DIFF_MAX_LINES {
        let hidden = rows.len() - DIFF_MAX_LINES;
        rows.truncate(DIFF_MAX_LINES);
        rows.push(row(DiffKind::Context, format!("… {hidden} more line(s)")));
    }
    rows
}

fn push_file_diff(rows: &mut Vec<DiffRow>, file: &patchbay_core::FileDiff) {
    for hunk in &file.hunks {
        rows.push(DiffRow {
            kind: DiffKind::Context,
            text: format!(
                "@@ -{},{} +{},{} @@",
                hunk.old_start, hunk.old_len, hunk.new_start, hunk.new_len
            ),
        });
        for line in &hunk.lines {
            let text = line.text.trim_end_matches('\n');
            let (kind, prefix) = match line.kind {
                DiffLineKind::Insert => (DiffKind::Add, '+'),
                DiffLineKind::Delete => (DiffKind::Del, '-'),
                DiffLineKind::Context => (DiffKind::Context, ' '),
            };
            rows.push(DiffRow {
                kind,
                text: format!("{prefix} {text}"),
            });
        }
    }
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
