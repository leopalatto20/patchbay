use std::io::{self, Write};

use patchbay_core::{
    ApplyReport, ConflictKind, RollbackReport, SyncBackupSummary, SyncConflict, SyncOp, SyncOpKind,
    SyncPlan, SyncWarning, TargetDiff,
};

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

pub(super) fn count_op_kinds(ops: &[SyncOp]) -> (usize, usize, usize) {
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
