import ael
import ael.impl
import ael.ref

# =============================================================================
# Workspace AST Linter Subsystem (R1: Explicit state-machine enforcement)
# =============================================================================

ael.Operation(ref.component("lint"), "lint_workspace") {
    title = "Lint workspace crates for implicit state machines"
    statement = "Walks all non-test Rust source files under crates/ (excluding patchbay-lint itself and #[derive(Parser/Args)] CLI structs) and flags structs with implicit boolean/Option state machines unless explicitly justified with a patchbay-lint: allow(...) comment."
    effects = ael.EffectSpec {
        has = ["io"]
        forbids = ["unsafe"]
    }
    post = ["Returns zero Violations iff every production struct complies with PatchBay's explicit state enum rules."]
}

ael.Decision("explicit_typestate_and_enums") {
    title = "Enforce explicit state enums and typestates with custom AST linter"
    statement = "Model lifecycle and mutually exclusive states as Rust enums and typestate structs, enforced in cargo test --workspace via patchbay-lint alongside Clippy excessive-bool denies."
    rationale = "Making invalid state combinations unrepresentable in the type system eliminates silent UI and sync-pipeline bugs."
    motivated_by = [ref.constraint("explicit_state_machines")]
    governs = [
        ref.component("lint")
        ref.component("core_engine").state("apply_pipeline")
        ref.component("core_engine").state("rollback_pipeline")
        ref.component("app_worker").state("sync_staging")
        ref.component("app_ui").state("worker_status")
    ]
    rejected_alternatives = {
        implicit_bool_option_flags = "Parallel bool and Option fields on structs allow invalid combinations such as Busy with 0 inflight commands or Symlink entries carrying a content_hash."
    }
}

impl.Bind(ref.component("lint").operation("lint_workspace")) {
    code = [
        impl.symbol("lint_workspace")
        impl.symbol("lint_source")
    ]
    verified_by = [
        impl.symbol("workspace_has_no_implicit_state_machines")
        impl.symbol("catches_confirm_option_and_inflight_activity_split")
        impl.symbol("catches_parallel_optional_state")
    ]
}
