use std::io::{self, Write};

use patchbay_adapters::{
    DiscoveryReport, DiscoverySource, EntryLinkKind, GroupRelation, ImportReport, ImportSkipReason,
    Ownership, SkillPresence,
};
use patchbay_core::PathContext;

use crate::format::format_detected;

pub fn write_discovery_report(
    out: &mut impl Write,
    ctx: &PathContext,
    report: &DiscoveryReport,
) -> io::Result<()> {
    writeln!(out, "PatchBay discovery (read-only)")?;
    writeln!(out, "  Store:         {}", ctx.patchbay_dir.display())?;
    writeln!(
        out,
        "  Shared skills: {} ({} found)",
        report.shared_skills_dir.display(),
        report.shared_skills.len()
    )?;
    for skill in &report.shared_skills {
        writeln!(
            out,
            "    - {} [{}] ({})",
            skill.raw_name,
            format_ownership(skill.ownership),
            format_link_kind(&skill.link_kind)
        )?;
        for diag in &skill.diagnostics {
            writeln!(out, "      ! [{:?}] {}", diag.kind, diag.message)?;
        }
    }
    writeln!(out)?;

    for agent in &report.agents {
        writeln!(
            out,
            "{} [{}]",
            agent.agent.display_name(),
            format_detected(agent.installed)
        )?;
        writeln!(out, "  config: {}", agent.config_root.display())?;
        writeln!(
            out,
            "  skills: {} ({} visible)",
            agent.skills_dir.display(),
            agent.skills.len()
        )?;
        for skill in &agent.skills {
            let presence = match skill.presence {
                SkillPresence::Explicit => "explicit",
                SkillPresence::ImplicitSharedPool => "implicit via ~/.agents/skills/",
            };
            writeln!(
                out,
                "    - {} [{}] ({}, {presence})",
                skill.raw_name,
                format_ownership(skill.ownership),
                format_link_kind(&skill.link_kind)
            )?;
            for diag in &skill.diagnostics {
                writeln!(out, "      ! [{:?}] {}", diag.kind, diag.message)?;
            }
        }
        writeln!(out, "  prompts: {} found", agent.prompts.len())?;
        for prompt in &agent.prompts {
            let slug = prompt
                .suggested_slug
                .as_ref()
                .map(|s| s.as_str())
                .unwrap_or("<invalid-slug>");
            let size = prompt
                .byte_len
                .map(|b| format!("{b} B"))
                .unwrap_or_else(|| "?".to_owned());
            let limit_flag = prompt
                .exceeds_byte_limit
                .map(|cap| format!(" [EXCEEDS {cap} B CAP]"))
                .unwrap_or_default();
            writeln!(
                out,
                "    - {} -> slug `{slug}` ({size}, {}, {}){limit_flag}",
                prompt.raw_name,
                format_ownership(prompt.ownership),
                format_link_kind(&prompt.link_kind)
            )?;
            for diag in &prompt.diagnostics {
                writeln!(out, "      ! [{:?}] {}", diag.kind, diag.message)?;
            }
        }
        for warn in &agent.warnings {
            writeln!(out, "  warning: {:?}: {}", warn.kind, warn.message)?;
        }
        writeln!(out)?;
    }

    if !report.skill_groups.is_empty() {
        writeln!(
            out,
            "Deduplicated skill groups ({}):",
            report.skill_groups.len()
        )?;
        for group in &report.skill_groups {
            let sources: Vec<String> = group
                .entries
                .iter()
                .map(|e| match e.source {
                    DiscoverySource::Agent(a) => match e.presence {
                        SkillPresence::Explicit => a.as_str().to_owned(),
                        SkillPresence::ImplicitSharedPool => format!("{}(shared)", a.as_str()),
                    },
                    DiscoverySource::SharedSkillsPool => "shared-pool".to_owned(),
                })
                .collect();
            let shadow = if group.opencode_shared_shadow {
                " [opencode-shadow]"
            } else {
                ""
            };
            writeln!(
                out,
                "  - `{}` [{}]{shadow} <- {}",
                group.slug,
                format_group_relation(group.relation),
                sources.join(", ")
            )?;
        }
        writeln!(out)?;
    }

    if !report.prompt_groups.is_empty() {
        writeln!(
            out,
            "Deduplicated prompt groups ({}):",
            report.prompt_groups.len()
        )?;
        for group in &report.prompt_groups {
            let agents: Vec<&str> = group.entries.iter().map(|e| e.agent.as_str()).collect();
            writeln!(
                out,
                "  - `{}` [{}] <- {}",
                group.slug,
                format_group_relation(group.relation),
                agents.join(", ")
            )?;
        }
        writeln!(out)?;
    }

    if !report.diagnostics.is_empty() {
        writeln!(out, "Diagnostics ({}):", report.diagnostics.len())?;
        for diag in &report.diagnostics {
            writeln!(
                out,
                "  - [{:?}] {}: {}",
                diag.kind,
                diag.path.display(),
                diag.message
            )?;
        }
    }

    Ok(())
}

pub fn write_import_report(
    out: &mut impl Write,
    ctx: &PathContext,
    result: &ImportReport,
) -> io::Result<()> {
    writeln!(
        out,
        "Import complete (store: {})",
        ctx.patchbay_dir.display()
    )?;
    writeln!(out, "  Imported: {}", result.imported.len())?;
    for item in &result.imported {
        let agents: Vec<&str> = item.enabled_agents.iter().map(|a| a.as_str()).collect();
        let enabled_str = if agents.is_empty() {
            "disabled".to_owned()
        } else {
            format!("enabled for [{}]", agents.join(", "))
        };
        let action = if item.replaced_existing {
            "replaced"
        } else {
            "imported"
        };
        writeln!(
            out,
            "    - {} `{}` ({action}, {enabled_str}) from {}",
            item.kind,
            item.slug,
            item.source_path.display()
        )?;
    }
    if !result.skipped.is_empty() {
        writeln!(out, "  Skipped:  {}", result.skipped.len())?;
        for item in &result.skipped {
            let slug = item
                .slug
                .as_ref()
                .map(|s| s.as_str())
                .unwrap_or("<no-slug>");
            writeln!(
                out,
                "    - {} `{slug}` ({}) at {}",
                item.kind,
                format_skip_reason(&item.reason),
                item.source_path.display()
            )?;
        }
    }
    Ok(())
}

fn format_group_relation(relation: GroupRelation) -> &'static str {
    match relation {
        GroupRelation::Unique => "unique",
        GroupRelation::SameTarget => "same-target",
        GroupRelation::IdenticalCopies => "identical-copies",
        GroupRelation::Diverged => "DIVERGED",
    }
}

fn format_ownership(ownership: Ownership) -> &'static str {
    match ownership {
        Ownership::Managed => "managed",
        Ownership::Unmanaged => "unmanaged",
    }
}

fn format_link_kind(kind: &EntryLinkKind) -> String {
    match kind {
        EntryLinkKind::Direct => "direct".to_owned(),
        EntryLinkKind::SymlinkToPatchbay { link_target, .. } => {
            format!("symlink->patchbay ({})", link_target.display())
        }
        EntryLinkKind::SymlinkToSharedPool { link_target, .. } => {
            format!("symlink->shared ({})", link_target.display())
        }
        EntryLinkKind::ExternalSymlink { link_target, .. } => {
            format!("EXTERNAL symlink ({})", link_target.display())
        }
        EntryLinkKind::BrokenSymlink { link_target } => {
            format!("BROKEN symlink ({})", link_target.display())
        }
        EntryLinkKind::CyclicSymlink { link_target } => {
            format!("CYCLIC symlink ({})", link_target.display())
        }
    }
}

fn format_skip_reason(reason: &ImportSkipReason) -> String {
    match reason {
        ImportSkipReason::AlreadyInStore => "already in store".to_owned(),
        ImportSkipReason::AlreadyManaged => "already managed".to_owned(),
        ImportSkipReason::DivergedConflict { paths } => {
            format!("diverged conflict across {} paths", paths.len())
        }
        ImportSkipReason::ExternalSymlink => "unmanaged external symlink".to_owned(),
        ImportSkipReason::NotImportable { reason } => format!("not importable: {reason}"),
    }
}
