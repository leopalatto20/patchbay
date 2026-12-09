//! Immutable, UI-ready snapshot built on the background worker from `patchbay-core` and
//! `patchbay-adapters` results. Views only read these types; they never touch the filesystem.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use patchbay_adapters::{
    ANTIGRAVITY_MAX_PROMPT_BYTES, DiscoveredSkill, DiscoveryDiagnosticKind, DiscoveryReport,
    DiscoverySource, EntryLinkKind, GroupRelation, MANAGED_PROMPT_FILE_PREFIX, Ownership,
    SkillGroup, is_skill_entry_eligible, pick_preferred_skill_entry, render_single_file_prompts,
};
use patchbay_core::{
    AgentId, DiffLineKind, PathContext, PromptModule, ResourceKind, Slug, StoreSnapshot,
    SyncBackupSummary, SyncOpKind, SyncPlan, SyncStrategy, TargetDiff, normalize_markdown_newlines,
    parse_prompt_md, render_prompt_with_passthrough_frontmatter,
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
    pub body: String,
    pub raw_markdown: String,
    pub kiro_filename: String,
    pub kiro_rendered: String,
    pub enabled: AgentFlags,
    pub dirty: AgentFlags,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnmanagedSteeringFile {
    pub filename: String,
    pub path: String,
    pub bytes: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptTargets {
    pub antigravity_path: String,
    pub opencode_path: String,
    pub kiro_dir: String,
    pub kiro_unmanaged: Vec<UnmanagedSteeringFile>,
}

impl Default for PromptTargets {
    fn default() -> Self {
        Self {
            antigravity_path: "~/.gemini/config/GEMINI.md".to_owned(),
            opencode_path: "~/.config/opencode/AGENTS.md".to_owned(),
            kiro_dir: "~/.kiro/steering/".to_owned(),
            kiro_unmanaged: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpClass {
    Create,
    Update,
    Remove,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffKind {
    Hunk,
    Context,
    Add,
    Del,
    Meta,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffRow {
    pub kind: DiffKind,
    pub old_line: Option<usize>,
    pub new_line: Option<usize>,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiffPayload {
    File {
        additions: usize,
        deletions: usize,
        rows: Vec<DiffRow>,
    },
    Symlink {
        target: String,
        old_source: Option<String>,
        new_source: Option<String>,
    },
    DirCopy {
        target: String,
        added_files: Vec<String>,
        removed_files: Vec<String>,
        modified_files: Vec<String>,
        skill_md_additions: usize,
        skill_md_deletions: usize,
        skill_md_rows: Vec<DiffRow>,
    },
    Summary(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpRow {
    pub key: String,
    pub tag: &'static str,
    pub class: OpClass,
    pub agent: AgentId,
    pub resource_kind: ResourceKind,
    pub title: String,
    pub path: String,
    pub note: Option<&'static str>,
    pub additions: usize,
    pub deletions: usize,
    pub payload: DiffPayload,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConflictRow {
    pub key: String,
    pub agent: AgentId,
    pub resource_kind: ResourceKind,
    pub title: String,
    pub path: String,
    pub target_path: PathBuf,
    pub kind_label: &'static str,
    pub message: String,
    pub adoptable: bool,
    pub payload: Option<DiffPayload>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackupCard {
    pub snapshot_id: String,
    pub created_at_unix_secs: u64,
    pub reason: String,
    pub agents: Vec<AgentId>,
    pub target_count: usize,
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
    pub prompt_targets: PromptTargets,
    pub gemini_bytes: usize,
    pub gemini_cap: usize,
    pub review: ReviewModel,
    pub backups: Vec<BackupCard>,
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
        loaded: true,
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
        let (payload, additions, deletions) = diff_payload(ctx, &op.diff);
        model.ops.push(OpRow {
            key: row_key(ctx, op.agent, &op.target_path),
            tag: op_tag(&op.kind),
            class,
            agent: op.agent,
            resource_kind: op.resource_kind,
            title: target_title(op.slug.as_ref(), &op.target_path),
            path: tilde(ctx, &op.target_path),
            note,
            additions,
            deletions,
            payload,
        });
    }
    for conflict in &plan.conflicts {
        let kind_label = match conflict.kind {
            patchbay_core::ConflictKind::UnmanagedExists => "Unmanaged target",
            patchbay_core::ConflictKind::ManagedDrift => "External drift",
            patchbay_core::ConflictKind::UnexpectedEntryKind => "Unexpected entry",
        };
        let payload = conflict.diff.as_ref().map(|diff| diff_payload(ctx, diff).0);
        model.conflicts.push(ConflictRow {
            key: row_key(ctx, conflict.agent, &conflict.target_path),
            agent: conflict.agent,
            resource_kind: conflict.resource_kind,
            title: target_title(conflict.slug.as_ref(), &conflict.target_path),
            path: tilde(ctx, &conflict.target_path),
            target_path: conflict.target_path.clone(),
            kind_label,
            message: conflict.message.clone(),
            adoptable: conflict.kind == patchbay_core::ConflictKind::UnmanagedExists,
            payload,
        });
    }
    model.warnings = plan.warnings.iter().map(|w| w.message.clone()).collect();
    model
        .warnings
        .extend(store.diagnostics.iter().map(|d| d.message.clone()));
    model
}

fn target_title(slug: Option<&Slug>, path: &Path) -> String {
    if let Some(slug) = slug {
        return slug.as_str().to_owned();
    }
    path.file_name()
        .map(|f| f.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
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

fn diff_payload(ctx: &PathContext, diff: &TargetDiff) -> (DiffPayload, usize, usize) {
    match diff {
        TargetDiff::File(file) => {
            let mut rows = Vec::new();
            push_file_diff(&mut rows, file);
            truncate_diff_rows(&mut rows);
            (
                DiffPayload::File {
                    additions: file.additions,
                    deletions: file.deletions,
                    rows,
                },
                file.additions,
                file.deletions,
            )
        }
        TargetDiff::Symlink {
            path,
            old_target,
            new_target,
        } => {
            let additions = usize::from(new_target.is_some());
            let deletions = usize::from(old_target.is_some());
            (
                DiffPayload::Symlink {
                    target: tilde(ctx, path),
                    old_source: old_target.as_deref().map(|p| tilde(ctx, p)),
                    new_source: new_target.as_deref().map(|p| tilde(ctx, p)),
                },
                additions,
                deletions,
            )
        }
        TargetDiff::DirCopy {
            path,
            added_files,
            removed_files,
            modified_files,
            skill_md_diff,
        } => {
            let mut skill_md_rows = Vec::new();
            let (skill_md_additions, skill_md_deletions) = match skill_md_diff {
                Some(file) => {
                    push_file_diff(&mut skill_md_rows, file);
                    truncate_diff_rows(&mut skill_md_rows);
                    (file.additions, file.deletions)
                }
                None => (0, 0),
            };
            let additions = added_files.len() + skill_md_additions;
            let deletions = removed_files.len() + skill_md_deletions;
            (
                DiffPayload::DirCopy {
                    target: tilde(ctx, path),
                    added_files: added_files
                        .iter()
                        .map(|f| f.display().to_string())
                        .collect(),
                    removed_files: removed_files
                        .iter()
                        .map(|f| f.display().to_string())
                        .collect(),
                    modified_files: modified_files
                        .iter()
                        .map(|f| f.display().to_string())
                        .collect(),
                    skill_md_additions,
                    skill_md_deletions,
                    skill_md_rows,
                },
                additions,
                deletions,
            )
        }
        TargetDiff::Summary { description, .. } => {
            (DiffPayload::Summary(description.clone()), 0, 0)
        }
    }
}

fn truncate_diff_rows(rows: &mut Vec<DiffRow>) {
    if rows.len() > DIFF_MAX_LINES {
        let hidden = rows.len() - DIFF_MAX_LINES;
        rows.truncate(DIFF_MAX_LINES);
        rows.push(DiffRow {
            kind: DiffKind::Meta,
            old_line: None,
            new_line: None,
            text: format!("… {hidden} more line(s)"),
        });
    }
}

fn push_file_diff(rows: &mut Vec<DiffRow>, file: &patchbay_core::FileDiff) {
    for hunk in &file.hunks {
        rows.push(DiffRow {
            kind: DiffKind::Hunk,
            old_line: None,
            new_line: None,
            text: format!(
                "@@ -{},{} +{},{} @@",
                hunk.old_start, hunk.old_len, hunk.new_start, hunk.new_len
            ),
        });
        let mut old_ln = hunk.old_start;
        let mut new_ln = hunk.new_start;
        for line in &hunk.lines {
            let text = line.text.trim_end_matches('\n').to_owned();
            match line.kind {
                DiffLineKind::Insert => {
                    rows.push(DiffRow {
                        kind: DiffKind::Add,
                        old_line: None,
                        new_line: Some(new_ln),
                        text,
                    });
                    new_ln += 1;
                }
                DiffLineKind::Delete => {
                    rows.push(DiffRow {
                        kind: DiffKind::Del,
                        old_line: Some(old_ln),
                        new_line: None,
                        text,
                    });
                    old_ln += 1;
                }
                DiffLineKind::Context => {
                    rows.push(DiffRow {
                        kind: DiffKind::Context,
                        old_line: Some(old_ln),
                        new_line: Some(new_ln),
                        text,
                    });
                    old_ln += 1;
                    new_ln += 1;
                }
            }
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

/// Live preview of one Kiro steering file (`patchbay-<slug>.md`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KiroPreviewFile {
    pub slug: Slug,
    pub title: String,
    pub filename: String,
    pub rendered: String,
    pub bytes: usize,
    pub dirty: bool,
}

/// Renders the exact single-file output (`GEMINI.md` or `AGENTS.md`) for an agent,
/// applying an optional unsaved editor draft `(slug, raw_markdown)` on top of `prompts`.
pub fn render_live_single_file(
    prompts: &[PromptCard],
    enabled: impl Fn(&PromptCard) -> bool,
    draft: Option<(&Slug, &str)>,
) -> (String, usize) {
    let mut modules: Vec<PromptModule> = Vec::new();
    for card in prompts {
        if !enabled(card) {
            continue;
        }
        let body = match draft {
            Some((draft_slug, raw)) if draft_slug == &card.slug => parse_prompt_md(&card.slug, raw)
                .map(|(_, _, body)| body)
                .unwrap_or_else(|_| raw.to_owned()),
            _ => card.body.clone(),
        };
        modules.push(PromptModule {
            slug: card.slug.clone(),
            title: card.title.clone(),
            order: card.position as u32,
            body,
            raw_markdown: String::new(),
            frontmatter_extra: BTreeMap::new(),
            enabled: BTreeSet::new(),
            source_path: PathBuf::new(),
        });
    }
    let count = modules.len();
    let refs: Vec<&PromptModule> = modules.iter().collect();
    (render_single_file_prompts(&refs), count)
}

/// Builds the live per-file preview list for Kiro (`~/.kiro/steering/patchbay-<slug>.md`),
/// applying an optional unsaved editor draft `(slug, raw_markdown)`.
pub fn render_live_kiro_files(
    prompts: &[PromptCard],
    enabled: impl Fn(&PromptCard) -> bool,
    draft: Option<(&Slug, &str)>,
) -> Vec<KiroPreviewFile> {
    let kiro_idx = agent_index(AgentId::Kiro);
    prompts
        .iter()
        .filter(|card| enabled(card))
        .map(|card| {
            let (rendered, draft_dirty) = match draft {
                Some((draft_slug, raw)) if draft_slug == &card.slug => {
                    let text = parse_prompt_md(&card.slug, raw)
                        .and_then(|(fm, _, body)| {
                            render_prompt_with_passthrough_frontmatter(&fm.extra, &body)
                        })
                        .unwrap_or_else(|_| normalize_markdown_newlines(raw));
                    (text, raw != card.raw_markdown)
                }
                _ => (card.kiro_rendered.clone(), false),
            };
            let bytes = rendered.len();
            KiroPreviewFile {
                slug: card.slug.clone(),
                title: card.title.clone(),
                filename: card.kiro_filename.clone(),
                rendered,
                bytes,
                dirty: card.dirty[kiro_idx] || draft_dirty,
            }
        })
        .collect()
}
