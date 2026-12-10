use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use patchbay_core::Slug;

use crate::discovery::types::{
    AgentDiscovery, DiscoveredPrompt, DiscoveredSkill, DiscoveryDiagnostic,
    DiscoveryDiagnosticKind, GroupRelation, PromptGroup, SkillGroup,
};
use crate::fs_inspect::Ownership;

pub(super) fn build_skill_groups(
    shared_skills: &[DiscoveredSkill],
    agents: &[AgentDiscovery],
    opencode_shadow_slugs: &BTreeSet<Slug>,
    diagnostics: &mut Vec<DiscoveryDiagnostic>,
) -> Vec<SkillGroup> {
    let mut by_slug: BTreeMap<Slug, Vec<DiscoveredSkill>> = BTreeMap::new();

    for skill in shared_skills {
        if let Some(slug) = &skill.suggested_slug {
            by_slug.entry(slug.clone()).or_default().push(skill.clone());
        }
    }
    for agent in agents {
        for skill in &agent.skills {
            if let Some(slug) = &skill.suggested_slug {
                by_slug.entry(slug.clone()).or_default().push(skill.clone());
            }
        }
    }

    let mut groups = Vec::with_capacity(by_slug.len());
    for (slug, mut entries) in by_slug {
        entries.sort_by(|a, b| {
            (a.source, a.presence, &a.path).cmp(&(b.source, b.presence, &b.path))
        });

        let (relation, canonical_sources) = classify_unmanaged_group(
            "skill",
            &slug,
            entries.len(),
            entries
                .iter()
                .filter(|e| e.ownership == Ownership::Unmanaged)
                .map(|e| (e.canonical_dir.as_ref(), e.content_hash.as_deref())),
            diagnostics,
        );

        groups.push(SkillGroup {
            opencode_shared_shadow: opencode_shadow_slugs.contains(&slug),
            slug,
            relation,
            canonical_sources,
            entries,
        });
    }

    groups
}

pub(super) fn build_prompt_groups(
    agents: &[AgentDiscovery],
    diagnostics: &mut Vec<DiscoveryDiagnostic>,
) -> Vec<PromptGroup> {
    let mut by_slug: BTreeMap<Slug, Vec<DiscoveredPrompt>> = BTreeMap::new();

    for agent in agents {
        for prompt in &agent.prompts {
            if let Some(slug) = &prompt.suggested_slug {
                by_slug.entry(slug.clone()).or_default().push(prompt.clone());
            }
        }
    }

    let mut groups = Vec::with_capacity(by_slug.len());
    for (slug, mut entries) in by_slug {
        entries.sort_by(|a, b| (a.agent, &a.path).cmp(&(b.agent, &b.path)));

        let (relation, _) = classify_unmanaged_group(
            "prompt",
            &slug,
            entries.len(),
            entries
                .iter()
                .filter(|e| e.ownership == Ownership::Unmanaged)
                .map(|e| (e.canonical_path.as_ref(), e.content_hash.as_deref())),
            diagnostics,
        );

        groups.push(PromptGroup {
            slug,
            relation,
            entries,
        });
    }

    groups
}

/// Classifies unmanaged entries for a single slug, excluding PatchBay-managed entries so editing
/// a canonical resource never makes the original unmanaged copy look like a conflict.
fn classify_unmanaged_group<'a>(
    kind_label: &str,
    slug: &Slug,
    total_entries: usize,
    unmanaged_entries: impl Iterator<Item = (Option<&'a PathBuf>, Option<&'a str>)>,
    diagnostics: &mut Vec<DiscoveryDiagnostic>,
) -> (GroupRelation, Vec<PathBuf>) {
    let mut canonical_set: BTreeSet<PathBuf> = BTreeSet::new();
    let mut hash_set: BTreeSet<&str> = BTreeSet::new();
    let mut any_missing_hash = false;

    for (canonical, hash) in unmanaged_entries {
        if let Some(c) = canonical {
            canonical_set.insert(c.clone());
            if hash.is_none() {
                any_missing_hash = true;
            }
        }
        if let Some(h) = hash {
            hash_set.insert(h);
        }
    }

    let relation = classify_relation(
        total_entries,
        canonical_set.len(),
        hash_set.len(),
        any_missing_hash,
    );

    if relation == GroupRelation::Diverged {
        let paths: Vec<String> = canonical_set
            .iter()
            .map(|p| p.display().to_string())
            .collect();
        diagnostics.push(DiscoveryDiagnostic {
            kind: DiscoveryDiagnosticKind::DivergedDuplicate,
            path: canonical_set.iter().next().cloned().unwrap_or_default(),
            message: format!(
                "{kind_label} `{slug}` has diverged content across locations: {}",
                paths.join(", ")
            ),
        });
    }

    (relation, canonical_set.into_iter().collect())
}

fn classify_relation(
    entry_count: usize,
    unique_canonical_count: usize,
    unique_hash_count: usize,
    any_missing_hash: bool,
) -> GroupRelation {
    if entry_count <= 1 {
        GroupRelation::Unique
    } else if unique_canonical_count <= 1 {
        GroupRelation::SameTarget
    } else if any_missing_hash || unique_hash_count > 1 {
        GroupRelation::Diverged
    } else {
        GroupRelation::IdenticalCopies
    }
}
