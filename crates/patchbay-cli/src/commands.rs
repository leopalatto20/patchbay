use std::io::{self, ErrorKind, Write};
use std::process::ExitCode;

use patchbay_adapters::{
    ImportConflictPolicy, ImportEnablement, ImportOptions, discover_all_for_store,
    import_discovered, plan_sync_for_store,
};
use patchbay_core::{PatchbayStore, PathContext, PlanOptions, RollbackOptions, Scope, StoreError};

use crate::cli::{
    Command, DiffArgs, ImportArgs, RollbackArgs, StatusArgs, SyncArgs, agents_to_set,
};
use crate::format::{
    write_apply_report, write_backup_list, write_conflicts, write_discovery_report,
    write_import_report, write_rollback_report, write_status_report, write_sync_plan,
    write_warnings,
};

pub fn dispatch(
    command: Command,
    ctx: &PathContext,
    cmd_prefix: &str,
    stdout: &mut impl Write,
    stderr: &mut impl Write,
) -> ExitCode {
    match command {
        Command::Discover => run_discover(ctx, stdout, stderr),
        Command::Status(args) => run_status(args, ctx, stdout, stderr),
        Command::Import(args) => run_import(args, ctx, stdout, stderr),
        Command::Diff(args) => run_diff(args, ctx, stdout, stderr),
        Command::Sync(args) => run_sync(args, ctx, cmd_prefix, stdout, stderr),
        Command::Rollback(args) => run_rollback(args, ctx, stdout, stderr),
    }
}

fn finish_write(result: io::Result<()>, stderr: &mut impl Write) -> ExitCode {
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) if err.kind() == ErrorKind::BrokenPipe => ExitCode::SUCCESS,
        Err(err) => {
            let _ = writeln!(stderr, "error: failed to write output: {err}");
            ExitCode::from(1)
        }
    }
}

fn run_discover(ctx: &PathContext, stdout: &mut impl Write, stderr: &mut impl Write) -> ExitCode {
    let store = PatchbayStore::new(ctx);
    let report = match discover_all_for_store(&store, ctx, &Scope::Global) {
        Ok(report) => report,
        Err(err) => {
            let _ = writeln!(stderr, "error: discovery failed: {err}");
            return ExitCode::from(1);
        }
    };
    finish_write(write_discovery_report(stdout, ctx, &report), stderr)
}

fn run_status(
    args: StatusArgs,
    ctx: &PathContext,
    stdout: &mut impl Write,
    stderr: &mut impl Write,
) -> ExitCode {
    let store = PatchbayStore::new(ctx);
    let scope = Scope::Global;
    let agent_filter = agents_to_set(&args.agents);

    let snapshot = match store.snapshot(&scope) {
        Ok(snapshot) => snapshot,
        Err(err) => {
            let _ = writeln!(stderr, "error: failed to read store snapshot: {err}");
            return ExitCode::from(1);
        }
    };
    let discovery = match discover_all_for_store(&store, ctx, &scope) {
        Ok(report) => report,
        Err(err) => {
            let _ = writeln!(stderr, "error: failed to discover agent configs: {err}");
            return ExitCode::from(1);
        }
    };
    let plan_options = PlanOptions {
        agents: agent_filter.clone(),
        ..PlanOptions::default()
    };
    let plan = match plan_sync_for_store(&store, ctx, &scope, &plan_options) {
        Ok(plan) => plan,
        Err(err) => {
            let _ = writeln!(stderr, "error: failed to compute sync status: {err}");
            return ExitCode::from(1);
        }
    };
    let backups = match store.list_sync_backups(&scope) {
        Ok(backups) => backups,
        Err(err) => {
            let _ = writeln!(stderr, "error: failed to list sync backups: {err}");
            return ExitCode::from(1);
        }
    };

    finish_write(
        write_status_report(
            stdout,
            ctx,
            &snapshot,
            &discovery,
            &plan,
            &backups,
            &agent_filter,
        ),
        stderr,
    )
}

fn run_import(
    args: ImportArgs,
    ctx: &PathContext,
    stdout: &mut impl Write,
    stderr: &mut impl Write,
) -> ExitCode {
    let mut options = ImportOptions::default();
    if args.replace {
        options.on_conflict = ImportConflictPolicy::Replace;
    } else if args.fail_on_conflict {
        options.on_conflict = ImportConflictPolicy::Fail;
    }
    if args.disabled {
        options.enablement = ImportEnablement::Disabled;
    }
    options.include_external_symlinks = args.include_external_symlinks;

    let store = PatchbayStore::new(ctx);
    let report = match discover_all_for_store(&store, ctx, &Scope::Global) {
        Ok(report) => report,
        Err(err) => {
            let _ = writeln!(stderr, "error: discovery failed: {err}");
            return ExitCode::from(1);
        }
    };

    if args.dry_run {
        let has_policy_flags = args.replace
            || args.fail_on_conflict
            || args.disabled
            || args.include_external_symlinks;
        let res = (|| -> io::Result<()> {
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
            Ok(())
        })();
        return finish_write(res, stderr);
    }

    match import_discovered(&store, &report, &options) {
        Ok(result) => finish_write(write_import_report(stdout, ctx, &result), stderr),
        Err(err) => {
            let _ = writeln!(stderr, "error: import failed: {err}");
            ExitCode::from(1)
        }
    }
}

fn run_diff(
    args: DiffArgs,
    ctx: &PathContext,
    stdout: &mut impl Write,
    stderr: &mut impl Write,
) -> ExitCode {
    let store = PatchbayStore::new(ctx);
    let options = args.to_plan_options();

    let plan = match plan_sync_for_store(&store, ctx, &Scope::Global, &options) {
        Ok(plan) => plan,
        Err(err) => {
            let _ = writeln!(stderr, "error: failed to compute sync diff: {err}");
            return ExitCode::from(1);
        }
    };

    finish_write(write_sync_plan(stdout, &plan), stderr)
}

fn run_sync(
    args: SyncArgs,
    ctx: &PathContext,
    cmd_prefix: &str,
    stdout: &mut impl Write,
    stderr: &mut impl Write,
) -> ExitCode {
    let store = PatchbayStore::new(ctx);
    let options = args.to_plan_options();

    let plan = match plan_sync_for_store(&store, ctx, &Scope::Global, &options) {
        Ok(plan) => plan,
        Err(err) => {
            let _ = writeln!(stderr, "error: failed to plan sync: {err}");
            return ExitCode::from(1);
        }
    };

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
        return ExitCode::from(1);
    }

    if plan.is_empty() {
        let res = (|| -> io::Result<()> {
            if !plan.warnings.is_empty() {
                write_warnings(stdout, &plan.warnings)?;
                writeln!(stdout)?;
            }
            writeln!(
                stdout,
                "Already up to date ({} unchanged target(s)).",
                plan.unchanged_count
            )
        })();
        return finish_write(res, stderr);
    }

    if args.dry_run {
        let res = (|| -> io::Result<()> {
            write_sync_plan(stdout, &plan)?;
            writeln!(stdout, "Dry run: no files were modified.")
        })();
        return finish_write(res, stderr);
    }

    match store.apply_sync_plan(&plan) {
        Ok(report) => {
            let res = (|| -> io::Result<()> {
                if !plan.warnings.is_empty() {
                    write_warnings(stdout, &plan.warnings)?;
                    writeln!(stdout)?;
                }
                write_apply_report(stdout, &report, cmd_prefix)
            })();
            finish_write(res, stderr)
        }
        Err(err) => {
            let _ = writeln!(stderr, "error: sync failed: {err}");
            ExitCode::from(1)
        }
    }
}

fn run_rollback(
    args: RollbackArgs,
    ctx: &PathContext,
    stdout: &mut impl Write,
    stderr: &mut impl Write,
) -> ExitCode {
    let store = PatchbayStore::new(ctx);
    let scope = Scope::Global;

    if args.list {
        return match store.list_sync_backups(&scope) {
            Ok(backups) => finish_write(write_backup_list(stdout, &backups), stderr),
            Err(err) => {
                let _ = writeln!(stderr, "error: failed to list sync backups: {err}");
                ExitCode::from(1)
            }
        };
    }

    let snapshot_id = match args.snapshot_id {
        Some(id) => {
            if !ctx.patchbay_dir.exists() {
                let _ = writeln!(
                    stderr,
                    "error: rollback failed: sync backup snapshot `{id}` not found"
                );
                return ExitCode::from(1);
            }
            id
        }
        None => match store.list_sync_backups(&scope) {
            Ok(backups) => match backups.into_iter().next() {
                Some(latest) => latest.snapshot_id,
                None => {
                    let _ = writeln!(stderr, "error: no sync backup snapshots found to roll back");
                    return ExitCode::from(1);
                }
            },
            Err(err) => {
                let _ = writeln!(stderr, "error: failed to list sync backups: {err}");
                return ExitCode::from(1);
            }
        },
    };

    let options = RollbackOptions {
        force: args.force,
        create_safety_snapshot: !args.no_safety_backup,
    };

    match store.rollback_sync(&scope, &snapshot_id, &options) {
        Ok(report) => finish_write(write_rollback_report(stdout, &report), stderr),
        Err(StoreError::RollbackDrift { snapshot_id, count }) => {
            let _ = writeln!(
                stderr,
                "error: rollback blocked: {count} target(s) were modified after snapshot `{snapshot_id}`"
            );
            let _ = writeln!(
                stderr,
                "Hint: re-run with `--force` to overwrite drifted targets (a safety backup will be created unless `--no-safety-backup` is passed)."
            );
            ExitCode::from(1)
        }
        Err(err) => {
            let _ = writeln!(stderr, "error: rollback failed: {err}");
            ExitCode::from(1)
        }
    }
}
