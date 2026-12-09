use std::collections::BTreeSet;
use std::io::{self, Write};

use patchbay_adapters::{
    DiscoveryReport, DiscoverySource, EntryLinkKind, GroupRelation, ImportReport, ImportSkipReason,
    Ownership, SkillPresence,
};
use patchbay_core::{
    AgentId, ApplyReport, ConflictKind, PathContext, RollbackReport, StoreSnapshot,
    SyncBackupSummary, SyncConflict, SyncOp, SyncOpKind, SyncPlan, SyncStrategy, SyncWarning,
    TargetDiff,
};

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
        let status = if agent.installed {
            "detected"
        } else {
            "not found"
        };
        writeln!(out, "{} [{}]", agent.agent.display_name(), status)?;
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
                "  - `{}` [{:?}]{shadow} <- {}",
                group.slug,
                group.relation,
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
            let relation = match group.relation {
                GroupRelation::Unique => "unique",
                GroupRelation::SameTarget => "same-target",
                GroupRelation::IdenticalCopies => "identical-copies",
                GroupRelation::Diverged => "DIVERGED",
            };
            writeln!(
                out,
                "  - `{}` [{relation}] <- {}",
                group.slug,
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

pub fn write_status_report(
    out: &mut impl Write,
    ctx: &PathContext,
    snapshot: &StoreSnapshot,
    discovery: &DiscoveryReport,
    plan: &SyncPlan,
    backups: &[SyncBackupSummary],
    agent_filter: &BTreeSet<AgentId>,
) -> io::Result<()> {
    let initialized = ctx.patchbay_dir.join("config.toml").is_file();
    let store_state = if initialized {
        "initialized"
    } else {
        "not initialized"
    };

    writeln!(out, "PatchBay status (read-only)")?;
    writeln!(
        out,
        "  Store:   {} ({store_state})",
        ctx.patchbay_dir.display()
    )?;
    writeln!(
        out,
        "  Catalog: {} skill(s), {} prompt(s)",
        snapshot.skills.len(),
        snapshot.prompts.len()
    )?;
    if let Some(latest) = backups.first() {
        writeln!(
            out,
            "  Backups: {} retained (latest: {})",
            backups.len(),
            latest.snapshot_id
        )?;
    } else {
        writeln!(out, "  Backups: 0 retained")?;
    }

    if !snapshot.diagnostics.is_empty() {
        writeln!(out, "  Store diagnostics ({}):", snapshot.diagnostics.len())?;
        for diag in &snapshot.diagnostics {
            writeln!(
                out,
                "    - [{:?}] {}: {}",
                diag.problem,
                diag.path.display(),
                diag.message
            )?;
        }
    }
    writeln!(out)?;

    writeln!(out, "Agents:")?;
    for agent in &discovery.agents {
        if !agent_filter.is_empty() && !agent_filter.contains(&agent.agent) {
            continue;
        }
        let detected = if agent.installed {
            "detected"
        } else {
            "not found"
        };
        let strategy = format_strategy(snapshot.strategy_for(agent.agent));
        let managed_skills = agent
            .skills
            .iter()
            .filter(|s| s.ownership == Ownership::Managed)
            .count();
        let unmanaged_skills = agent.skills.len() - managed_skills;
        let managed_prompts = agent
            .prompts
            .iter()
            .filter(|p| p.ownership == Ownership::Managed)
            .count();
        let unmanaged_prompts = agent.prompts.len() - managed_prompts;

        writeln!(
            out,
            "  {} [{detected}] (strategy: {strategy})",
            agent.agent.display_name()
        )?;
        writeln!(out, "    config:  {}", agent.config_root.display())?;
        writeln!(
            out,
            "    skills:  {managed_skills} managed, {unmanaged_skills} unmanaged"
        )?;
        writeln!(
            out,
            "    prompts: {managed_prompts} managed, {unmanaged_prompts} unmanaged"
        )?;
    }
    writeln!(out)?;

    let drift_conflicts: Vec<&SyncConflict> = plan
        .conflicts
        .iter()
        .filter(|c| c.kind == ConflictKind::ManagedDrift)
        .collect();
    let unmanaged_conflicts: Vec<&SyncConflict> = plan
        .conflicts
        .iter()
        .filter(|c| c.kind == ConflictKind::UnmanagedExists)
        .collect();
    let other_conflicts: Vec<&SyncConflict> = plan
        .conflicts
        .iter()
        .filter(|c| c.kind == ConflictKind::UnexpectedEntryKind)
        .collect();

    writeln!(out, "Sync status:")?;
    if plan.is_empty() {
        writeln!(
            out,
            "  Up to date ({} unchanged target(s)).",
            plan.unchanged_count
        )?;
    } else {
        let (creates, updates, removals) = count_op_kinds(&plan.ops);
        writeln!(
            out,
            "  Pending ops: {} ({creates} create, {updates} update/replace, {removals} remove), {} unchanged",
            plan.ops.len(),
            plan.unchanged_count
        )?;
        writeln!(out, "  Drift:       {} target(s)", drift_conflicts.len())?;
        writeln!(
            out,
            "  Collisions:  {} unmanaged target(s)",
            unmanaged_conflicts.len()
        )?;
        if !other_conflicts.is_empty() {
            writeln!(
                out,
                "  Other:       {} unexpected entry conflict(s)",
                other_conflicts.len()
            )?;
        }

        if !drift_conflicts.is_empty() {
            writeln!(out)?;
            writeln!(out, "Drifted managed targets:")?;
            for conflict in &drift_conflicts {
                writeln!(
                    out,
                    "  - [{}] {} ({})",
                    conflict.agent.as_str(),
                    conflict.target_path.display(),
                    conflict.message
                )?;
            }
        }

        if !unmanaged_conflicts.is_empty() {
            writeln!(out)?;
            writeln!(out, "Unmanaged collisions:")?;
            for conflict in &unmanaged_conflicts {
                writeln!(
                    out,
                    "  - [{}] {} ({})",
                    conflict.agent.as_str(),
                    conflict.target_path.display(),
                    conflict.message
                )?;
            }
        }

        if !other_conflicts.is_empty() {
            writeln!(out)?;
            writeln!(out, "Other blocking conflicts:")?;
            for conflict in &other_conflicts {
                writeln!(
                    out,
                    "  - [{}] {} ({})",
                    conflict.agent.as_str(),
                    conflict.target_path.display(),
                    conflict.message
                )?;
            }
        }
    }

    if !plan.warnings.is_empty() {
        writeln!(out)?;
        write_warnings(out, &plan.warnings)?;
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

pub fn write_sync_plan(out: &mut impl Write, plan: &SyncPlan) -> io::Result<()> {
    if !plan.warnings.is_empty() {
        write_warnings(out, &plan.warnings)?;
        writeln!(out)?;
    }

    if plan.is_empty() {
        writeln!(
            out,
            "No pending changes ({} unchanged target(s)).",
            plan.unchanged_count
        )?;
        return Ok(());
    }

    if !plan.ops.is_empty() {
        let (creates, updates, removals) = count_op_kinds(&plan.ops);
        writeln!(
            out,
            "Planned changes: {} op(s) ({creates} create, {updates} update/replace, {removals} remove; {} unchanged)",
            plan.ops.len(),
            plan.unchanged_count
        )?;
        writeln!(out)?;

        for op in &plan.ops {
            write_sync_op(out, op)?;
        }
    }

    if !plan.conflicts.is_empty() {
        write_conflicts(out, &plan.conflicts)?;
    }

    Ok(())
}

pub fn write_warnings(out: &mut impl Write, warnings: &[SyncWarning]) -> io::Result<()> {
    writeln!(out, "Warnings ({}):", warnings.len())?;
    for warn in warnings {
        writeln!(
            out,
            "  - [{}: {:?}] {}: {}",
            warn.agent.as_str(),
            warn.kind,
            warn.path.display(),
            warn.message
        )?;
    }
    Ok(())
}

pub fn write_conflicts(out: &mut impl Write, conflicts: &[SyncConflict]) -> io::Result<()> {
    writeln!(out, "Blocking conflicts ({}):", conflicts.len())?;
    let mut has_unmanaged = false;
    let mut has_drift = false;

    for conflict in conflicts {
        let label = match conflict.kind {
            ConflictKind::UnmanagedExists => {
                has_unmanaged = true;
                "UNMANAGED"
            }
            ConflictKind::ManagedDrift => {
                has_drift = true;
                "DRIFT"
            }
            ConflictKind::UnexpectedEntryKind => "UNEXPECTED",
        };
        let slug = conflict
            .slug
            .as_ref()
            .map(|s| format!(" `{s}`"))
            .unwrap_or_default();
        writeln!(
            out,
            "  [{label}] [{}] {}{slug}: {}",
            conflict.agent.as_str(),
            conflict.resource_kind,
            conflict.target_path.display()
        )?;
        writeln!(out, "    {}", conflict.message)?;
        if let Some(diff) = &conflict.diff {
            write_target_diff(out, diff, "    ")?;
        }
    }

    if has_unmanaged || has_drift {
        writeln!(out)?;
        if has_unmanaged {
            writeln!(
                out,
                "Hint: re-run with `--adopt` to adopt unmanaged collisions (backed up before overwrite)."
            )?;
        }
        if has_drift {
            writeln!(
                out,
                "Hint: re-run with `--force` to overwrite or remove drifted managed targets (backed up before overwrite)."
            )?;
        }
    }

    Ok(())
}

pub fn write_apply_report(
    out: &mut impl Write,
    report: &ApplyReport,
    cmd_prefix: &str,
) -> io::Result<()> {
    writeln!(
        out,
        "Sync complete: {} op(s) applied ({} created, {} updated, {} removed)",
        report.applied_ops, report.created, report.updated, report.removed
    )?;
    writeln!(out, "  Manifest entries: {}", report.manifest_entries)?;
    if let Some(snapshot_id) = &report.backup_snapshot_id {
        writeln!(out, "  Backup snapshot:  {snapshot_id}")?;
        writeln!(
            out,
            "  Undo with:        {cmd_prefix} rollback {snapshot_id}"
        )?;
    }
    Ok(())
}

pub fn write_backup_list(out: &mut impl Write, backups: &[SyncBackupSummary]) -> io::Result<()> {
    if backups.is_empty() {
        writeln!(out, "No sync backup snapshots found.")?;
        return Ok(());
    }

    writeln!(
        out,
        "Sync backup snapshots ({}, newest first):",
        backups.len()
    )?;
    for backup in backups {
        let agents: Vec<&str> = backup.agents.iter().map(|a| a.as_str()).collect();
        let agents_str = if agents.is_empty() {
            "none".to_owned()
        } else {
            agents.join(", ")
        };
        writeln!(
            out,
            "  - {}  (unix={}, reason={}, agents=[{agents_str}], targets={})",
            backup.snapshot_id, backup.created_at_unix_secs, backup.reason, backup.target_count
        )?;
    }
    Ok(())
}

pub fn write_rollback_report(out: &mut impl Write, report: &RollbackReport) -> io::Result<()> {
    writeln!(
        out,
        "Rollback complete (restored snapshot `{}`)",
        report.restored_snapshot_id
    )?;
    writeln!(out, "  Restored targets: {}", report.restored_targets)?;
    writeln!(out, "  Removed targets:  {}", report.removed_targets)?;
    writeln!(
        out,
        "  Manifest entries: {}",
        report.manifest_entries_restored
    )?;
    if let Some(safety_id) = &report.safety_snapshot_id {
        writeln!(out, "  Safety snapshot:  {safety_id}")?;
    }
    if !report.drifted_targets.is_empty() {
        writeln!(
            out,
            "  Overwritten drifted targets ({}):",
            report.drifted_targets.len()
        )?;
        for (path, reason) in &report.drifted_targets {
            writeln!(out, "    - {}: {reason}", path.display())?;
        }
    }
    Ok(())
}

fn write_sync_op(out: &mut impl Write, op: &SyncOp) -> io::Result<()> {
    let verb = match &op.kind {
        SyncOpKind::CreateFile { .. }
        | SyncOpKind::CreateSymlink { .. }
        | SyncOpKind::CreateDirCopy { .. } => "CREATE",
        SyncOpKind::UpdateFile { .. }
        | SyncOpKind::UpdateSymlink { .. }
        | SyncOpKind::UpdateDirCopy { .. } => "UPDATE",
        SyncOpKind::RemoveFile { .. }
        | SyncOpKind::RemoveSymlink { .. }
        | SyncOpKind::RemoveDirCopy { .. } => "REMOVE",
        SyncOpKind::ReplaceEntry { .. } => "REPLACE",
    };

    let slug = op
        .slug
        .as_ref()
        .map(|s| format!(" `{s}`"))
        .unwrap_or_default();
    let mut tags = Vec::new();
    if op.adopts_unmanaged {
        tags.push("adopts-unmanaged");
    }
    if op.drifted {
        tags.push("drifted");
    }
    let tag_str = if tags.is_empty() {
        String::new()
    } else {
        format!(" [{}]", tags.join(", "))
    };

    writeln!(
        out,
        "[{verb}] [{}] {}{slug}: {}{tag_str}",
        op.agent.as_str(),
        op.resource_kind,
        op.target_path.display()
    )?;
    write_target_diff(out, &op.diff, "  ")?;
    writeln!(out)?;
    Ok(())
}

fn write_target_diff(out: &mut impl Write, diff: &TargetDiff, indent: &str) -> io::Result<()> {
    match diff {
        TargetDiff::File(fd) => {
            writeln!(out, "{indent}(+{} / -{} lines)", fd.additions, fd.deletions)?;
            for line in fd.unified_text.lines() {
                writeln!(out, "{indent}{line}")?;
            }
        }
        TargetDiff::Symlink {
            old_target,
            new_target,
            ..
        } => match (old_target, new_target) {
            (None, Some(new)) => writeln!(out, "{indent}symlink: (none) -> {}", new.display())?,
            (Some(old), None) => writeln!(out, "{indent}symlink: {} -> (removed)", old.display())?,
            (Some(old), Some(new)) => writeln!(
                out,
                "{indent}symlink: {} -> {}",
                old.display(),
                new.display()
            )?,
            (None, None) => writeln!(out, "{indent}symlink: unchanged")?,
        },
        TargetDiff::DirCopy {
            added_files,
            removed_files,
            modified_files,
            skill_md_diff,
            ..
        } => {
            writeln!(
                out,
                "{indent}dir copy: +{} added, ~{} modified, -{} removed",
                added_files.len(),
                modified_files.len(),
                removed_files.len()
            )?;
            for path in added_files {
                writeln!(out, "{indent}  + {}", path.display())?;
            }
            for path in modified_files {
                writeln!(out, "{indent}  ~ {}", path.display())?;
            }
            for path in removed_files {
                writeln!(out, "{indent}  - {}", path.display())?;
            }
            if let Some(fd) = skill_md_diff {
                writeln!(
                    out,
                    "{indent}SKILL.md (+{} / -{} lines):",
                    fd.additions, fd.deletions
                )?;
                for line in fd.unified_text.lines() {
                    writeln!(out, "{indent}  {line}")?;
                }
            }
        }
        TargetDiff::Summary { description, .. } => {
            writeln!(out, "{indent}{description}")?;
        }
    }
    Ok(())
}

fn count_op_kinds(ops: &[SyncOp]) -> (usize, usize, usize) {
    let mut creates = 0usize;
    let mut updates = 0usize;
    let mut removals = 0usize;
    for op in ops {
        match op.kind {
            SyncOpKind::CreateFile { .. }
            | SyncOpKind::CreateSymlink { .. }
            | SyncOpKind::CreateDirCopy { .. } => creates += 1,
            SyncOpKind::UpdateFile { .. }
            | SyncOpKind::UpdateSymlink { .. }
            | SyncOpKind::UpdateDirCopy { .. }
            | SyncOpKind::ReplaceEntry { .. } => updates += 1,
            SyncOpKind::RemoveFile { .. }
            | SyncOpKind::RemoveSymlink { .. }
            | SyncOpKind::RemoveDirCopy { .. } => removals += 1,
        }
    }
    (creates, updates, removals)
}

fn format_strategy(strategy: SyncStrategy) -> &'static str {
    match strategy {
        SyncStrategy::Symlink => "symlink",
        SyncStrategy::Copy => "copy",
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
