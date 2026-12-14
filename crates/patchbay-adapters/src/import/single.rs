use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use patchbay_core::{AgentId, OnConflict, PatchbayStore, ResourceKind, Slug, StoreError};

use crate::discovery::{DiscoveredPrompt, DiscoveredSkill, DiscoveryDiagnostic, Importability};
use crate::import::types::{
    ImportConflictPolicy, ImportEnablement, ImportError, ImportOptions, ImportOutcome,
    ImportSkipReason, ImportedItem, SkippedItem,
};

struct ImportSource<'a> {
    kind: ResourceKind,
    suggested_slug: Option<&'a Slug>,
    discovered_path: &'a Path,
    source_path: &'a Path,
    importability: Importability,
    diagnostics: &'a [DiscoveryDiagnostic],
}

enum ImportPrecheck {
    Skip(SkippedItem),
    Proceed { slug: Slug, already_exists: bool },
}

fn prepare_single_import(
    store: &PatchbayStore,
    source: &ImportSource<'_>,
    slug_override: Option<Slug>,
    options: &ImportOptions,
) -> Result<ImportPrecheck, ImportError> {
    let slug = slug_override
        .or_else(|| source.suggested_slug.cloned())
        .ok_or_else(|| ImportError::MissingSlug {
            kind: source.kind,
            path: source.discovered_path.to_path_buf(),
        })?;

    if source.importability == Importability::Blocked {
        let reason = summarize_diagnostics(source.diagnostics.iter().map(|d| d.message.as_str()));
        return Err(ImportError::NotImportable {
            kind: source.kind,
            path: source.discovered_path.to_path_buf(),
            reason,
        });
    }

    let already_exists = store.contains(&options.scope, source.kind, &slug)?;
    if already_exists {
        match options.on_conflict {
            ImportConflictPolicy::Skip => {
                return Ok(ImportPrecheck::Skip(SkippedItem {
                    kind: source.kind,
                    slug: Some(slug),
                    source_path: source.source_path.to_path_buf(),
                    reason: ImportSkipReason::AlreadyInStore,
                }));
            }
            ImportConflictPolicy::Fail => {
                return Err(ImportError::AlreadyExists {
                    kind: source.kind,
                    slug,
                });
            }
            ImportConflictPolicy::Replace => {}
        }
    }

    Ok(ImportPrecheck::Proceed {
        slug,
        already_exists,
    })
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
    let source_dir = discovered
        .canonical_dir
        .as_deref()
        .unwrap_or(&discovered.path);
    let source = ImportSource {
        kind: ResourceKind::Skill,
        suggested_slug: discovered.suggested_slug.as_ref(),
        discovered_path: &discovered.path,
        source_path: source_dir,
        importability: discovered.importability(),
        diagnostics: &discovered.diagnostics,
    };

    let (slug, already_exists) = match prepare_single_import(store, &source, slug_override, options)?
    {
        ImportPrecheck::Skip(item) => return Ok(ImportOutcome::Skipped(item)),
        ImportPrecheck::Proceed {
            slug,
            already_exists,
        } => (slug, already_exists),
    };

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
    let source_path = discovered
        .canonical_path
        .as_deref()
        .unwrap_or(&discovered.path);
    let source = ImportSource {
        kind: ResourceKind::Prompt,
        suggested_slug: discovered.suggested_slug.as_ref(),
        discovered_path: &discovered.path,
        source_path,
        importability: discovered.importability(),
        diagnostics: &discovered.diagnostics,
    };

    let (slug, already_exists) = match prepare_single_import(store, &source, slug_override, options)?
    {
        ImportPrecheck::Skip(item) => return Ok(ImportOutcome::Skipped(item)),
        ImportPrecheck::Proceed {
            slug,
            already_exists,
        } => (slug, already_exists),
    };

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

pub(super) fn pick_preferred_prompt_entry(
    entries: &[DiscoveredPrompt],
    include_external_symlinks: bool,
) -> Option<&DiscoveredPrompt> {
    entries
        .iter()
        .find(|e| e.is_eligible_for_import(include_external_symlinks))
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
