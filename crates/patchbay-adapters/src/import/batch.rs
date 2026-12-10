use std::collections::BTreeSet;
use std::path::PathBuf;

use patchbay_core::{AgentId, PatchbayStore, ResourceKind};

use crate::discovery::{DiscoveryReport, GroupRelation, PromptGroup, SkillGroup};
use crate::fs_inspect::Ownership;
use crate::import::single::{
    enable_agents_for_skill_entry, import_prompt, import_skill, is_per_item_error,
    pick_preferred_prompt_entry, pick_preferred_skill_entry, summarize_diagnostics,
};
use crate::import::types::{
    ImportConflictPolicy, ImportError, ImportOptions, ImportOutcome, ImportReport,
    ImportSkipReason, SkippedItem,
};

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
    if options.on_conflict == ImportConflictPolicy::Fail {
        precheck_fail_conflicts(store, report, options)?;
    }

    let mut out = ImportReport::default();
    for group in &report.skill_groups {
        import_skill_group(store, group, options, &mut out)?;
    }
    for group in &report.prompt_groups {
        import_prompt_group(store, group, options, &mut out)?;
    }
    Ok(out)
}

/// When `Fail` is requested, pre-check every importable candidate slug before writing anything
/// so conflict failures are all-or-nothing rather than leaving a half-imported store.
fn precheck_fail_conflicts(
    store: &PatchbayStore,
    report: &DiscoveryReport,
    options: &ImportOptions,
) -> Result<(), ImportError> {
    let scope_layout = store.layout().scope_layout(&options.scope)?;

    for group in &report.skill_groups {
        if group.entries.iter().all(|e| e.ownership == Ownership::Managed)
            || group.relation == GroupRelation::Diverged
        {
            continue;
        }
        if pick_preferred_skill_entry(&group.entries, options.include_external_symlinks).is_some()
            && scope_layout.skill_dir(&group.slug).exists()
        {
            return Err(ImportError::AlreadyExists {
                kind: ResourceKind::Skill,
                slug: group.slug.clone(),
            });
        }
    }

    for group in &report.prompt_groups {
        if group.entries.iter().all(|e| e.ownership == Ownership::Managed)
            || group.relation == GroupRelation::Diverged
        {
            continue;
        }
        if pick_preferred_prompt_entry(&group.entries, options.include_external_symlinks).is_some()
            && scope_layout.prompt_file(&group.slug).exists()
        {
            return Err(ImportError::AlreadyExists {
                kind: ResourceKind::Prompt,
                slug: group.slug.clone(),
            });
        }
    }

    Ok(())
}

fn import_skill_group(
    store: &PatchbayStore,
    group: &SkillGroup,
    options: &ImportOptions,
    out: &mut ImportReport,
) -> Result<(), ImportError> {
    if group.entries.iter().all(|e| e.ownership == Ownership::Managed) {
        if let Some(first) = group.entries.first() {
            out.skipped.push(SkippedItem {
                kind: ResourceKind::Skill,
                slug: Some(group.slug.clone()),
                source_path: first.path.clone(),
                reason: ImportSkipReason::AlreadyManaged,
            });
        }
        return Ok(());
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
        return Ok(());
    }

    let Some(entry) = pick_preferred_skill_entry(&group.entries, options.include_external_symlinks)
    else {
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
        return Ok(());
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

    Ok(())
}

fn import_prompt_group(
    store: &PatchbayStore,
    group: &PromptGroup,
    options: &ImportOptions,
    out: &mut ImportReport,
) -> Result<(), ImportError> {
    if group.entries.iter().all(|e| e.ownership == Ownership::Managed) {
        if let Some(first) = group.entries.first() {
            out.skipped.push(SkippedItem {
                kind: ResourceKind::Prompt,
                slug: Some(group.slug.clone()),
                source_path: first.path.clone(),
                reason: ImportSkipReason::AlreadyManaged,
            });
        }
        return Ok(());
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
        return Ok(());
    }

    let Some(entry) =
        pick_preferred_prompt_entry(&group.entries, options.include_external_symlinks)
    else {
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
        return Ok(());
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

    Ok(())
}
