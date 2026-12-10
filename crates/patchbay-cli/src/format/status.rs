use std::collections::BTreeSet;
use std::io::{self, Write};

use patchbay_adapters::{DiscoveryReport, Ownership};
use patchbay_core::{
    AgentId, ConflictKind, PathContext, StoreSnapshot, SyncBackupSummary, SyncConflict, SyncPlan,
    SyncStrategy,
};

use crate::format::format_detected;
use crate::format::sync::{count_op_kinds, write_warnings};

#[allow(clippy::too_many_arguments)]
pub fn write_status_report(
    out: &mut impl Write,
    ctx: &PathContext,
    store_initialized: bool,
    snapshot: &StoreSnapshot,
    discovery: &DiscoveryReport,
    plan: &SyncPlan,
    backups: &[SyncBackupSummary],
    agent_filter: &BTreeSet<AgentId>,
) -> io::Result<()> {
    let store_state = if store_initialized {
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
        let detected = format_detected(agent.installed);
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

        write_conflict_section(out, "Drifted managed targets:", &drift_conflicts)?;
        write_conflict_section(out, "Unmanaged collisions:", &unmanaged_conflicts)?;
        write_conflict_section(out, "Other blocking conflicts:", &other_conflicts)?;
    }

    if !plan.warnings.is_empty() {
        writeln!(out)?;
        write_warnings(out, &plan.warnings)?;
    }

    Ok(())
}

fn write_conflict_section(
    out: &mut impl Write,
    heading: &str,
    conflicts: &[&SyncConflict],
) -> io::Result<()> {
    if conflicts.is_empty() {
        return Ok(());
    }
    writeln!(out)?;
    writeln!(out, "{heading}")?;
    for conflict in conflicts {
        writeln!(
            out,
            "  - [{}] {} ({})",
            conflict.agent.as_str(),
            conflict.target_path.display(),
            conflict.message
        )?;
    }
    Ok(())
}

fn format_strategy(strategy: SyncStrategy) -> &'static str {
    match strategy {
        SyncStrategy::Symlink => "symlink",
        SyncStrategy::Copy => "copy",
    }
}
