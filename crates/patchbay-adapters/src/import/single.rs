use std::collections::BTreeSet;
use std::fs;

use patchbay_core::{AgentId, OnConflict, PatchbayStore, ResourceKind, Slug, StoreError};

use crate::discovery::{
    DiscoveredPrompt, DiscoveredSkill, DiscoverySource, SkillGroup, SkillPresence,
};
use crate::fs_inspect::Ownership;
use crate::import::types::{
    ImportConflictPolicy, ImportEnablement, ImportError, ImportOptions, ImportOutcome,
    ImportSkipReason, ImportedItem, SkippedItem,
};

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
    group: &SkillGroup,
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

pub(super) fn pick_preferred_prompt_entry(
    entries: &[DiscoveredPrompt],
    include_external_symlinks: bool,
) -> Option<&DiscoveredPrompt> {
    entries.iter().find(|e| {
        e.ownership == Ownership::Unmanaged
            && e.is_importable()
            && (include_external_symlinks || !e.is_external_symlink())
    })
}

pub(super) fn is_per_item_error(err: &ImportError) -> bool {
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

pub(super) fn summarize_diagnostics<'a>(messages: impl Iterator<Item = &'a str>) -> String {
    let joined: Vec<&str> = messages.collect();
    if joined.is_empty() {
        "resource failed validation".to_owned()
    } else {
        joined.join("; ")
    }
}
