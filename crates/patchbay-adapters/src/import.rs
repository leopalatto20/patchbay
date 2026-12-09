use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::PathBuf;

use patchbay_core::{AgentId, OnConflict, PatchbayStore, ResourceKind, Scope, Slug, StoreError};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::discovery::{
    DiscoveredPrompt, DiscoveredSkill, DiscoveryReport, DiscoverySource, GroupRelation,
    SkillPresence,
};
use crate::fs_inspect::Ownership;

/// How import handles a slug that already exists in `PatchbayStore`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ImportConflictPolicy {
    /// Leave the existing canonical store entry untouched and record a skip.
    #[default]
    Skip,
    /// Return an [`ImportError::AlreadyExists`] error.
    Fail,
    /// Replace the existing canonical store entry (backing it up via `PatchbayStore`).
    Replace,
}

/// How agent enablement is configured for newly imported resources.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ImportEnablement {
    /// Auto-enable for the agent(s) where the resource was discovered.
    /// Resources found only in `~/.agents/skills/` (no agent observing them) remain disabled.
    #[default]
    DiscoveredAgents,
    /// Import disabled for all agents until explicitly enabled.
    Disabled,
}

/// Configuration for importing discovered skills and prompts into `PatchbayStore`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportOptions {
    pub scope: Scope,
    pub on_conflict: ImportConflictPolicy,
    pub enablement: ImportEnablement,
    /// When `false` (default), unmanaged external symlinks (e.g., external Kiro steering symlinks)
    /// are skipped during batch import and left untouched.
    pub include_external_symlinks: bool,
}

impl Default for ImportOptions {
    fn default() -> Self {
        Self {
            scope: Scope::Global,
            on_conflict: ImportConflictPolicy::Skip,
            enablement: ImportEnablement::DiscoveredAgents,
            include_external_symlinks: false,
        }
    }
}

/// Fatal errors returned by import operations.
#[derive(Debug, Error)]
pub enum ImportError {
    #[error(transparent)]
    Store(#[from] StoreError),

    #[error("I/O error reading source at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },

    #[error("{kind} at {path} is not importable: {reason}")]
    NotImportable {
        kind: ResourceKind,
        path: PathBuf,
        reason: String,
    },

    #[error("{kind} at {path} has no valid slug; provide a slug override")]
    MissingSlug { kind: ResourceKind, path: PathBuf },

    #[error("{kind} `{slug}` already exists in canonical store")]
    AlreadyExists { kind: ResourceKind, slug: Slug },
}

/// Reason an item was skipped during import.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum ImportSkipReason {
    AlreadyInStore,
    AlreadyManaged,
    DivergedConflict { paths: Vec<PathBuf> },
    ExternalSymlink,
    NotImportable { reason: String },
}

/// Summary of a single resource imported into `PatchbayStore`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportedItem {
    pub kind: ResourceKind,
    pub slug: Slug,
    pub source_path: PathBuf,
    pub enabled_agents: BTreeSet<AgentId>,
    pub replaced_existing: bool,
}

/// Summary of a single resource skipped during import.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkippedItem {
    pub kind: ResourceKind,
    pub slug: Option<Slug>,
    pub source_path: PathBuf,
    pub reason: ImportSkipReason,
}

/// Outcome of importing a single discovered skill or prompt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImportOutcome {
    Imported(ImportedItem),
    Skipped(SkippedItem),
}

/// Aggregate result of batch-importing a [`DiscoveryReport`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ImportReport {
    pub imported: Vec<ImportedItem>,
    pub skipped: Vec<SkippedItem>,
}

/// Imports a single [`DiscoveredSkill`] into `store` without modifying or deleting the source.
///
/// Use `slug_override` to supply a custom canonical slug (e.g., to resolve a diverged conflict
/// or non-slug directory name) and `enable_for` to specify explicit agent enablement.
pub fn import_skill(
    store: &PatchbayStore,
    discovered: &DiscoveredSkill,
    slug_override: Option<Slug>,
    enable_for: &[AgentId],
    options: &ImportOptions,
) -> Result<ImportOutcome, ImportError> {
    let slug = slug_override
        .or_else(|| discovered.suggested_slug.clone())
        .ok_or_else(|| ImportError::MissingSlug {
            kind: ResourceKind::Skill,
            path: discovered.path.clone(),
        })?;

    if !discovered.is_importable() {
        let reason =
            summarize_diagnostics(discovered.diagnostics.iter().map(|d| d.message.as_str()));
        return Err(ImportError::NotImportable {
            kind: ResourceKind::Skill,
            path: discovered.path.clone(),
            reason,
        });
    }

    let source_dir = discovered
        .canonical_dir
        .as_deref()
        .unwrap_or(&discovered.path);

    let scope_layout = store.layout().scope_layout(&options.scope)?;
    let already_exists = scope_layout.skill_dir(&slug).exists();

    if already_exists {
        match options.on_conflict {
            ImportConflictPolicy::Skip => {
                return Ok(ImportOutcome::Skipped(SkippedItem {
                    kind: ResourceKind::Skill,
                    slug: Some(slug),
                    source_path: source_dir.to_path_buf(),
                    reason: ImportSkipReason::AlreadyInStore,
                }));
            }
            ImportConflictPolicy::Fail => {
                return Err(ImportError::AlreadyExists {
                    kind: ResourceKind::Skill,
                    slug,
                });
            }
            ImportConflictPolicy::Replace => {}
        }
    }

    let store_conflict = match options.on_conflict {
        ImportConflictPolicy::Replace => OnConflict::Replace,
        ImportConflictPolicy::Fail | ImportConflictPolicy::Skip => OnConflict::Fail,
    };

    store.create_skill_from_dir(&options.scope, &slug, source_dir, store_conflict)?;

    let mut enabled_agents = BTreeSet::new();
    if options.enablement == ImportEnablement::DiscoveredAgents {
        for &agent in enable_for {
            store.set_skill_enabled(&options.scope, &slug, agent, true)?;
            enabled_agents.insert(agent);
        }
    }

    Ok(ImportOutcome::Imported(ImportedItem {
        kind: ResourceKind::Skill,
        slug,
        source_path: source_dir.to_path_buf(),
        enabled_agents,
        replaced_existing: already_exists,
    }))
}

/// Imports a single [`DiscoveredPrompt`] into `store` verbatim without modifying or deleting the source.
///
/// Passthrough YAML frontmatter (such as Kiro's `inclusion:` field) is preserved verbatim.
pub fn import_prompt(
    store: &PatchbayStore,
    discovered: &DiscoveredPrompt,
    slug_override: Option<Slug>,
    enable_for: &[AgentId],
    options: &ImportOptions,
) -> Result<ImportOutcome, ImportError> {
    let slug = slug_override
        .or_else(|| discovered.suggested_slug.clone())
        .ok_or_else(|| ImportError::MissingSlug {
            kind: ResourceKind::Prompt,
            path: discovered.path.clone(),
        })?;

    if !discovered.is_importable() {
        let reason =
            summarize_diagnostics(discovered.diagnostics.iter().map(|d| d.message.as_str()));
        return Err(ImportError::NotImportable {
            kind: ResourceKind::Prompt,
            path: discovered.path.clone(),
            reason,
        });
    }

    let source_path = discovered
        .canonical_path
        .as_deref()
        .unwrap_or(&discovered.path);

    let scope_layout = store.layout().scope_layout(&options.scope)?;
    let already_exists = scope_layout.prompt_file(&slug).exists();

    if already_exists {
        match options.on_conflict {
            ImportConflictPolicy::Skip => {
                return Ok(ImportOutcome::Skipped(SkippedItem {
                    kind: ResourceKind::Prompt,
                    slug: Some(slug),
                    source_path: source_path.to_path_buf(),
                    reason: ImportSkipReason::AlreadyInStore,
                }));
            }
            ImportConflictPolicy::Fail => {
                return Err(ImportError::AlreadyExists {
                    kind: ResourceKind::Prompt,
                    slug,
                });
            }
            ImportConflictPolicy::Replace => {}
        }
    }

    let raw_markdown = fs::read_to_string(source_path).map_err(|source| ImportError::Io {
        path: source_path.to_path_buf(),
        source,
    })?;

    store.save_prompt(&options.scope, &slug, &raw_markdown)?;

    let mut enabled_agents = BTreeSet::new();
    if options.enablement == ImportEnablement::DiscoveredAgents {
        for &agent in enable_for {
            store.set_prompt_enabled(&options.scope, &slug, agent, true)?;
            enabled_agents.insert(agent);
        }
    }

    Ok(ImportOutcome::Imported(ImportedItem {
        kind: ResourceKind::Prompt,
        slug,
        source_path: source_path.to_path_buf(),
        enabled_agents,
        replaced_existing: already_exists,
    }))
}

/// Batch-imports all non-conflicting discovered skills and prompts from a [`DiscoveryReport`].
///
/// - Diverged duplicates are skipped with [`ImportSkipReason::DivergedConflict`] so the user can
///   resolve them explicitly via [`import_skill`] / [`import_prompt`].
/// - Unmanaged external symlinks are skipped by default (`options.include_external_symlinks == false`).
/// - Original files and symlinks in all agent directories and `~/.agents/skills/` are never mutated.
pub fn import_discovered(
    store: &PatchbayStore,
    report: &DiscoveryReport,
    options: &ImportOptions,
) -> Result<ImportReport, ImportError> {
    let mut out = ImportReport::default();

    // When `Fail` is requested, pre-check every importable candidate slug before writing anything
    // so conflict failures are all-or-nothing rather than leaving a half-imported store.
    if options.on_conflict == ImportConflictPolicy::Fail {
        let scope_layout = store.layout().scope_layout(&options.scope)?;
        for group in &report.skill_groups {
            if group
                .entries
                .iter()
                .all(|e| e.ownership == Ownership::Managed)
                || group.relation == GroupRelation::Diverged
            {
                continue;
            }
            if pick_preferred_skill_entry(&group.entries, options.include_external_symlinks)
                .is_some()
                && scope_layout.skill_dir(&group.slug).exists()
            {
                return Err(ImportError::AlreadyExists {
                    kind: ResourceKind::Skill,
                    slug: group.slug.clone(),
                });
            }
        }
        for group in &report.prompt_groups {
            if group
                .entries
                .iter()
                .all(|e| e.ownership == Ownership::Managed)
                || group.relation == GroupRelation::Diverged
            {
                continue;
            }
            if pick_preferred_prompt_entry(&group.entries, options.include_external_symlinks)
                .is_some()
                && scope_layout.prompt_file(&group.slug).exists()
            {
                return Err(ImportError::AlreadyExists {
                    kind: ResourceKind::Prompt,
                    slug: group.slug.clone(),
                });
            }
        }
    }

    for group in &report.skill_groups {
        if group
            .entries
            .iter()
            .all(|e| e.ownership == Ownership::Managed)
        {
            if let Some(first) = group.entries.first() {
                out.skipped.push(SkippedItem {
                    kind: ResourceKind::Skill,
                    slug: Some(group.slug.clone()),
                    source_path: first.path.clone(),
                    reason: ImportSkipReason::AlreadyManaged,
                });
            }
            continue;
        }

        if group.relation == GroupRelation::Diverged {
            out.skipped.push(SkippedItem {
                kind: ResourceKind::Skill,
                slug: Some(group.slug.clone()),
                source_path: group
                    .canonical_sources
                    .first()
                    .cloned()
                    .unwrap_or_else(|| group.entries[0].path.clone()),
                reason: ImportSkipReason::DivergedConflict {
                    paths: group.canonical_sources.clone(),
                },
            });
            continue;
        }

        let candidate =
            pick_preferred_skill_entry(&group.entries, options.include_external_symlinks);
        let Some(entry) = candidate else {
            let first = &group.entries[0];
            let reason = if group
                .entries
                .iter()
                .filter(|e| e.ownership == Ownership::Unmanaged)
                .all(|e| e.is_external_symlink())
            {
                ImportSkipReason::ExternalSymlink
            } else {
                ImportSkipReason::NotImportable {
                    reason: summarize_diagnostics(
                        first.diagnostics.iter().map(|d| d.message.as_str()),
                    ),
                }
            };
            out.skipped.push(SkippedItem {
                kind: ResourceKind::Skill,
                slug: Some(group.slug.clone()),
                source_path: first.path.clone(),
                reason,
            });
            continue;
        };

        // Only auto-enable agents that explicitly have a valid, non-excluded entry for this skill.
        // Shared-pool-only skills (including OpenCode's implicit ~/.agents/skills/ visibility)
        // stay disabled until explicitly enabled, preventing duplicate-load collisions on sync.
        let enable_for =
            enable_agents_for_skill_entry(group, entry, options.include_external_symlinks, false);

        match import_skill(store, entry, Some(group.slug.clone()), &enable_for, options) {
            Ok(ImportOutcome::Imported(item)) => out.imported.push(item),
            Ok(ImportOutcome::Skipped(item)) => out.skipped.push(item),
            Err(err) if is_per_item_error(&err) => out.skipped.push(SkippedItem {
                kind: ResourceKind::Skill,
                slug: Some(group.slug.clone()),
                source_path: entry.path.clone(),
                reason: ImportSkipReason::NotImportable {
                    reason: err.to_string(),
                },
            }),
            Err(err) => return Err(err),
        }
    }

    for group in &report.prompt_groups {
        if group
            .entries
            .iter()
            .all(|e| e.ownership == Ownership::Managed)
        {
            if let Some(first) = group.entries.first() {
                out.skipped.push(SkippedItem {
                    kind: ResourceKind::Prompt,
                    slug: Some(group.slug.clone()),
                    source_path: first.path.clone(),
                    reason: ImportSkipReason::AlreadyManaged,
                });
            }
            continue;
        }

        if group.relation == GroupRelation::Diverged {
            let paths: Vec<PathBuf> = group
                .entries
                .iter()
                .filter(|e| e.ownership == Ownership::Unmanaged)
                .map(|e| e.canonical_path.clone().unwrap_or_else(|| e.path.clone()))
                .collect();
            out.skipped.push(SkippedItem {
                kind: ResourceKind::Prompt,
                slug: Some(group.slug.clone()),
                source_path: paths
                    .first()
                    .cloned()
                    .unwrap_or_else(|| group.entries[0].path.clone()),
                reason: ImportSkipReason::DivergedConflict { paths },
            });
            continue;
        }

        let candidate =
            pick_preferred_prompt_entry(&group.entries, options.include_external_symlinks);
        let Some(entry) = candidate else {
            let first = &group.entries[0];
            let reason = if group
                .entries
                .iter()
                .filter(|e| e.ownership == Ownership::Unmanaged)
                .all(|e| e.is_external_symlink())
            {
                ImportSkipReason::ExternalSymlink
            } else {
                ImportSkipReason::NotImportable {
                    reason: summarize_diagnostics(
                        first.diagnostics.iter().map(|d| d.message.as_str()),
                    ),
                }
            };
            out.skipped.push(SkippedItem {
                kind: ResourceKind::Prompt,
                slug: Some(group.slug.clone()),
                source_path: first.path.clone(),
                reason,
            });
            continue;
        };

        let enable_for: Vec<AgentId> = group
            .entries
            .iter()
            .filter(|e| {
                e.is_importable() && (options.include_external_symlinks || !e.is_external_symlink())
            })
            .map(|e| e.agent)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();

        match import_prompt(store, entry, Some(group.slug.clone()), &enable_for, options) {
            Ok(ImportOutcome::Imported(item)) => out.imported.push(item),
            Ok(ImportOutcome::Skipped(item)) => out.skipped.push(item),
            Err(err) if is_per_item_error(&err) => out.skipped.push(SkippedItem {
                kind: ResourceKind::Prompt,
                slug: Some(group.slug.clone()),
                source_path: entry.path.clone(),
                reason: ImportSkipReason::NotImportable {
                    reason: err.to_string(),
                },
            }),
            Err(err) => return Err(err),
        }
    }

    Ok(out)
}

/// Returns true if an unmanaged discovered skill entry is eligible for import under the given policy.
pub fn is_skill_entry_eligible(entry: &DiscoveredSkill, include_external_symlinks: bool) -> bool {
    entry.ownership == Ownership::Unmanaged
        && entry.is_importable()
        && (include_external_symlinks || !entry.is_external_symlink())
}

/// Picks the preferred unmanaged skill entry to import from a group (preferring `~/.agents/skills/`).
pub fn pick_preferred_skill_entry(
    entries: &[DiscoveredSkill],
    include_external_symlinks: bool,
) -> Option<&DiscoveredSkill> {
    // Prefer the canonical shared-pool entry if present, otherwise any direct/eligible entry.
    entries
        .iter()
        .find(|e| {
            e.source == DiscoverySource::SharedSkillsPool
                && is_skill_entry_eligible(e, include_external_symlinks)
        })
        .or_else(|| {
            entries
                .iter()
                .find(|e| is_skill_entry_eligible(e, include_external_symlinks))
        })
}

/// Computes the agents that should be auto-enabled when importing `entry` from `group`.
///
/// When `match_content_hash` is true (e.g. choosing one copy of a diverged group), only agents
/// holding a matching content hash are enabled.
pub fn enable_agents_for_skill_entry(
    group: &crate::discovery::SkillGroup,
    entry: &DiscoveredSkill,
    include_external_symlinks: bool,
    match_content_hash: bool,
) -> Vec<AgentId> {
    group
        .entries
        .iter()
        .filter(|e| {
            e.presence == SkillPresence::Explicit
                && e.is_importable()
                && (include_external_symlinks || !e.is_external_symlink())
                && (!match_content_hash || e.content_hash == entry.content_hash)
        })
        .filter_map(|e| match e.source {
            DiscoverySource::Agent(agent) => Some(agent),
            DiscoverySource::SharedSkillsPool => None,
        })
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

fn pick_preferred_prompt_entry(
    entries: &[DiscoveredPrompt],
    include_external_symlinks: bool,
) -> Option<&DiscoveredPrompt> {
    entries.iter().find(|e| {
        e.ownership == Ownership::Unmanaged
            && e.is_importable()
            && (include_external_symlinks || !e.is_external_symlink())
    })
}

fn is_per_item_error(err: &ImportError) -> bool {
    matches!(
        err,
        ImportError::NotImportable { .. }
            | ImportError::MissingSlug { .. }
            | ImportError::Io { .. }
            | ImportError::Store(
                StoreError::InvalidSkill { .. }
                    | StoreError::InvalidPrompt { .. }
                    | StoreError::UnsafePath { .. }
                    | StoreError::SymlinkEncountered { .. }
            )
    )
}

fn summarize_diagnostics<'a>(messages: impl Iterator<Item = &'a str>) -> String {
    let joined: Vec<&str> = messages.collect();
    if joined.is_empty() {
        "resource failed validation".to_owned()
    } else {
        joined.join("; ")
    }
}
