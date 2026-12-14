import ael
import ael.impl
import ael.ref

# =============================================================================
# CLI Subsystem (R2: Thin read-only-by-default CLI shell)
# =============================================================================

ael.Invariant("cli_readonly_by_default") {
    category = "safety"
    title = "CLI commands are read-only by default"
    statement = "Invoking patchbay with no subcommand (defaults to discover), status, diff, import --dry-run, sync --dry-run, or rollback --list must never mutate disk or initialize an uninitialized canonical store."
    scope = [ref.component("cli")]
}

ael.Operation(ref.component("cli"), "dispatch_readonly") {
    title = "Dispatch read-only CLI inspection commands"
    statement = "Executes discover, status, diff, --dry-run previews, and rollback --list using injected --home/--store PathContext and formats reports to stdout without mutating disk."
    calls = [
        ref.component("adapters").operation("discover_workspace")
        ref.component("adapters").operation("plan_store_sync")
    ]
    effects = ael.EffectSpec {
        has = ["io"]
        forbids = ["unsafe"]
    }
    post = [
        "Zero files or directories are created or modified in the store or agent directories."
        "BrokenPipe on stdout exits cleanly with ExitCode::SUCCESS."
    ]
    satisfies = [ref.requirement("cli_and_desktop_parity")]
    preserves = [ref.invariant("cli_readonly_by_default")]
}

ael.Operation(ref.component("cli"), "dispatch_mutating") {
    title = "Dispatch explicit mutating CLI commands"
    statement = "Executes explicit import, sync, and rollback commands, aborting with non-zero exit status and zero disk mutations when blocking conflicts or unforced drift exist."
    calls = [
        ref.component("adapters").operation("import_discovered")
        ref.component("adapters").operation("plan_store_sync")
        ref.component("core_engine").operation("apply_sync")
        ref.component("core_engine").operation("rollback_sync")
    ]
    effects = ael.EffectSpec {
        has = ["io", "blocking"]
        forbids = ["unsafe"]
    }
    post = [
        "Sync aborts before apply when plan.has_conflicts() is true and prints actionable conflict details to stderr."
        "Rollback refuses to overwrite drifted targets unless --force is passed."
    ]
    errors = {
        NonZeroExit = "Returned on blocking sync conflicts, rollback drift, missing snapshots, or I/O failures."
    }
    satisfies = [ref.requirement("cli_and_desktop_parity")]
}

impl.Bind(ref.component("cli").operation("dispatch_readonly")) {
    code = [
        impl.symbol("dispatch")
        impl.symbol("run_discover")
        impl.symbol("run_status")
        impl.symbol("run_diff")
    ]
    verified_by = [
        impl.symbol("read_only_commands_never_create_store_when_uninitialized")
        impl.symbol("agent_filter_scopes_status_diff_and_sync")
    ]
}

impl.Bind(ref.component("cli").operation("dispatch_mutating")) {
    code = [
        impl.symbol("run_import")
        impl.symbol("run_sync")
        impl.symbol("run_rollback")
    ]
    verified_by = [
        impl.symbol("end_to_end_discover_import_status_diff_sync_and_rollback")
        impl.symbol("drift_blocks_sync_and_rollback_until_force")
        impl.symbol("invalid_usage_and_missing_snapshots_return_clean_exit_codes")
    ]
}

impl.Bind(ref.invariant("cli_readonly_by_default")) {
    verified_by = [
        impl.symbol("read_only_commands_never_create_store_when_uninitialized")
    ]
}
