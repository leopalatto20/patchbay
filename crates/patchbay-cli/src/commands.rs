use std::io::{self, ErrorKind, Write};
use std::process::ExitCode;

use patchbay_adapters::{
    discover_all_for_store, import_discovered, inspect_workspace, plan_sync_for_store,
};
use patchbay_core::{PatchbayStore, PathContext, PlanOptions, Scope, StoreError};

use crate::cli::{
    Command, ImportArgs, PlanArgs, RollbackArgs, StatusArgs, SyncArgs, agents_to_set,
};
use crate::format::{
    write_apply_report, write_backup_list, write_conflicts, write_discovery_report,
    write_import_report, write_rollback_report, write_status_report, write_sync_plan,
    write_warnings,
};

enum CliError {
    Io(io::Error),
    Message(String),
    AlreadyReported,
}

impl From<io::Error> for CliError {
    fn from(err: io::Error) -> Self {
        Self::Io(err)
    }
}

type CliResult = Result<(), CliError>;

pub fn dispatch(
    command: Command,
    ctx: &PathContext,
    cmd_prefix: &str,
    stdout: &mut impl Write,
    stderr: &mut impl Write,
) -> ExitCode {
    let result = match command {
        Command::Discover => run_discover(ctx, stdout),
        Command::Status(args) => run_status(args, ctx, stdout),
        Command::Import(args) => run_import(args, ctx, stdout),
        Command::Diff(args) => run_diff(args, ctx, stdout),
        Command::Sync(args) => run_sync(args, ctx, cmd_prefix, stdout, stderr),
        Command::Rollback(args) => run_rollback(args, ctx, stdout, stderr),
    };

    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(CliError::Io(err)) if err.kind() == ErrorKind::BrokenPipe => ExitCode::SUCCESS,
        Err(CliError::Io(err)) => {
            let _ = writeln!(stderr, "error: failed to write output: {err}");
            ExitCode::from(1)
        }
        Err(CliError::Message(msg)) => {
            let _ = writeln!(stderr, "error: {msg}");
            ExitCode::from(1)
        }
        Err(CliError::AlreadyReported) => ExitCode::from(1),
    }
}

fn run_discover(ctx: &PathContext, stdout: &mut impl Write) -> CliResult {
    let store = PatchbayStore::new(ctx);
    let report = discover_all_for_store(&store, ctx, &Scope::Global)
        .map_err(|err| CliError::Message(format!("discovery failed: {err}")))?;
    write_discovery_report(stdout, ctx, &report)?;
    Ok(())
}

fn run_status(args: StatusArgs, ctx: &PathContext, stdout: &mut impl Write) -> CliResult {
    let store = PatchbayStore::new(ctx);
    let agent_filter = agents_to_set(&args.agents);
    let plan_options = PlanOptions {
        agents: agent_filter.clone(),
        ..PlanOptions::default()
    };
    let workspace = inspect_workspace(&store, ctx, &Scope::Global, &plan_options)
        .map_err(|err| CliError::Message(format!("failed to compute status: {err}")))?;

    write_status_report(stdout, ctx, &workspace, &agent_filter)?;
    Ok(())
}

fn run_import(args: ImportArgs, ctx: &PathContext, stdout: &mut impl Write) -> CliResult {
    let options = args.to_import_options();
    let store = PatchbayStore::new(ctx);
    let report = discover_all_for_store(&store, ctx, &Scope::Global)
        .map_err(|err| CliError::Message(format!("discovery failed: {err}")))?;

    if args.dry_run {
        let has_policy_flags = args.replace
            || args.fail_on_conflict
            || args.disabled
            || args.include_external_symlinks;
        write_discovery_report(stdout, ctx, &report)?;
        writeln!(
            stdout,
            "Dry run: no files were written to {}",
            ctx.patchbay_dir.display()
        )?;
        if has_policy_flags {
            writeln!(
                stdout,
                "Note: `--dry-run` only prints the discovery report; import policy flags are evaluated during actual import."
            )?;
        }
        return Ok(());
    }

    let result = import_discovered(&store, &report, &options)
        .map_err(|err| CliError::Message(format!("import failed: {err}")))?;
    write_import_report(stdout, ctx, &result)?;
    Ok(())
}

fn run_diff(args: PlanArgs, ctx: &PathContext, stdout: &mut impl Write) -> CliResult {
    let store = PatchbayStore::new(ctx);
    let options = args.to_plan_options();
    let plan = plan_sync_for_store(&store, ctx, &Scope::Global, &options)
        .map_err(|err| CliError::Message(format!("failed to compute sync diff: {err}")))?;
    write_sync_plan(stdout, &plan)?;
    Ok(())
}

fn run_sync(
    args: SyncArgs,
    ctx: &PathContext,
    cmd_prefix: &str,
    stdout: &mut impl Write,
    stderr: &mut impl Write,
) -> CliResult {
    let store = PatchbayStore::new(ctx);
    let options = args.to_plan_options();
    let plan = plan_sync_for_store(&store, ctx, &Scope::Global, &options)
        .map_err(|err| CliError::Message(format!("failed to plan sync: {err}")))?;

    if plan.has_conflicts() {
        if !plan.warnings.is_empty() {
            let _ = write_warnings(stderr, &plan.warnings);
            let _ = writeln!(stderr);
        }
        let _ = write_conflicts(stderr, &plan.conflicts);
        let _ = writeln!(
            stderr,
            "error: sync aborted due to {} blocking conflict(s); no files were modified",
            plan.conflicts.len()
        );
        return Err(CliError::AlreadyReported);
    }

    if plan.is_empty() {
        if !plan.warnings.is_empty() {
            write_warnings(stdout, &plan.warnings)?;
            writeln!(stdout)?;
        }
        writeln!(
            stdout,
            "Already up to date ({} unchanged target(s)).",
            plan.unchanged_count
        )?;
        return Ok(());
    }

    if args.dry_run {
        write_sync_plan(stdout, &plan)?;
        writeln!(stdout, "Dry run: no files were modified.")?;
        return Ok(());
    }

    let report = store
        .apply_sync_plan(&plan)
        .map_err(|err| CliError::Message(format!("sync failed: {err}")))?;
    if !plan.warnings.is_empty() {
        write_warnings(stdout, &plan.warnings)?;
        writeln!(stdout)?;
    }
    write_apply_report(stdout, &report, cmd_prefix)?;
    Ok(())
}

fn run_rollback(
    args: RollbackArgs,
    ctx: &PathContext,
    stdout: &mut impl Write,
    stderr: &mut impl Write,
) -> CliResult {
    let store = PatchbayStore::new(ctx);
    let scope = Scope::Global;

    if args.list {
        let backups = store
            .list_sync_backups(&scope)
            .map_err(|err| CliError::Message(format!("failed to list sync backups: {err}")))?;
        write_backup_list(stdout, &backups)?;
        return Ok(());
    }

    let options = args.to_rollback_options();
    match store.rollback_sync(&scope, args.snapshot_id.as_deref(), &options) {
        Ok(report) => {
            write_rollback_report(stdout, &report)?;
            Ok(())
        }
        Err(StoreError::NoSyncBackups) => Err(CliError::Message(
            "no sync backup snapshots found to roll back".to_owned(),
        )),
        Err(StoreError::RollbackDrift { snapshot_id, count }) => {
            let _ = writeln!(
                stderr,
                "error: rollback blocked: {count} target(s) were modified after snapshot `{snapshot_id}`"
            );
            let _ = writeln!(
                stderr,
                "Hint: re-run with `--force` to overwrite drifted targets (a safety backup will be created unless `--no-safety-backup` is passed)."
            );
            Err(CliError::AlreadyReported)
        }
        Err(err) => Err(CliError::Message(format!("rollback failed: {err}"))),
    }
}
