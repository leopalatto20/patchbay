import ael
import ael.impl
import ael.ref

# =============================================================================
# System-wide Intent: Requirements, Constraints, Cross-cutting Invariants,
# Assumptions, Tradeoffs, Flows, and Top-Level Component Graph
# =============================================================================

# --- Requirements ---

ael.Requirement("canonical_skill_and_prompt_sync") {
    title = "Canonical skill and prompt sync"
    statement = "Manage canonical Skills (SKILL.md directories) and ordered Global System Prompts across Antigravity, OpenCode, and Kiro with per-agent toggles, diff previews, atomic sync, and rollback."
    rationale = "Users maintain one canonical store (~/.config/patchbay/) instead of manually duplicating and drifting skill directories and system prompts across coding agents."
}

ael.Requirement("non_destructive_discovery_and_import") {
    title = "Non-destructive cross-agent discovery and import"
    statement = "Discover existing skills and global prompts across Antigravity, OpenCode, Kiro, and the shared ~/.agents/skills/ pool read-only, and import selected items into the canonical store without mutating original agent files."
    rationale = "Onboarding existing agent setups must never corrupt or delete user-authored skills or symlinks."
}

ael.Requirement("cli_and_desktop_parity") {
    title = "CLI and desktop control-plane parity"
    statement = "Expose discovery, status, diff preview, import, sync, and rollback workflows through both the thin patchbay CLI and the native Rune desktop application."
    rationale = "Interactive visual review and scriptable CLI automation share the exact same core and adapter semantics."
}

# --- System-wide Constraints ---

ael.Constraint("scope_modeled_upfront") {
    category = "compatibility"
    title = "Model Scope upfront in core APIs"
    statement = "Core store, manifest, and sync APIs must preserve both Scope::Global and Scope::Project(PathBuf) even while the desktop UI exposes Global first."
    scope = [ref.component("core_model"), ref.component("core_engine")]
}

ael.Constraint("no_real_home_in_tests") {
    category = "policy"
    title = "Isolate tests from developer HOME"
    statement = "Automated tests must inject a temporary PathContext and never read or write the developer's real $HOME."
    scope = [
        ref.component("core_model")
        ref.component("core_engine")
        ref.component("adapters")
        ref.component("cli")
        ref.component("app_worker")
    ]
}

ael.Constraint("explicit_state_machines") {
    category = "policy"
    title = "Explicit state enums across workspace crates"
    statement = "Production Rust structs across workspace crates must represent lifecycle and mutually exclusive states as explicit enums/typestates rather than parallel bool or Option fields, enforced by patchbay-lint and workspace Clippy denies."
    scope = [
        ref.component("core_model")
        ref.component("core_engine")
        ref.component("adapters")
        ref.component("cli")
        ref.component("app_ui")
        ref.component("app_worker")
    ]
}

ael.Constraint("pinned_rune_workspace_revs") {
    category = "platform"
    title = "Synchronized Rune git rev pins"
    statement = "All anomalyco/rune git rev pins and [patch.crates-io] overrides in root Cargo.toml must stay pinned to the exact same commit."
    scope = [ref.component("app")]
}

# --- Cross-cutting Invariants ---

ael.Invariant("never_clobber_unmanaged_targets") {
    category = "safety"
    title = "Never clobber unmanaged user targets"
    statement = "Sync planning and apply must never overwrite, adopt, or delete unmanaged user files or symlinks inside target agent directories (including unmanaged Kiro steering files and external symlinks) unless tracked in manifest.toml or explicitly approved via --adopt / approved_unmanaged."
    scope = [ref.component("core_engine"), ref.component("adapters")]
    when = [
        ael.ConfigGate {
            config = ref.component("core_engine").config("plan_adopt_unmanaged")
            any_of = ["false"]
        }
    ]
}

ael.Invariant("path_and_symlink_safety") {
    category = "security"
    title = "Path traversal and nested symlink rejection"
    statement = "Slugs and backup snapshot IDs must reject path separators and traversal segments, canonical store reads/writes and safe directory copies must reject nested symlinks, and copied files must strip setuid/setgid/sticky permission bits."
    scope = [ref.component("core_model"), ref.component("core_engine")]
    assumes = [ref.assumption("single_user_local_fs_trust")]
}

ael.Invariant("deterministic_plan_and_render") {
    category = "consistency"
    title = "Deterministic prompt rendering, plans, and diffs"
    statement = "Repeated prompt rendering, sync planning, and catalog/config serialization over unchanged state must produce deterministically ordered, byte-identical output and zero spurious diffs."
    scope = [ref.component("core_engine"), ref.component("adapters")]
}

ael.Invariant("non_blocking_ui_thread") {
    category = "liveness"
    title = "Non-blocking Rune UI thread with isolated worker"
    statement = "All disk I/O, agent discovery, store mutations, sync execution, and rollback run on the off-UI-thread background worker; the UI thread drains events non-blockingly and worker panics are caught with catch_unwind."
    scope = [ref.component("app_ui"), ref.component("app_worker")]
}

# --- Assumptions ---

ael.Assumption("same_filesystem_atomic_rename") {
    title = "Atomic rename and advisory lock on local filesystem"
    statement = "The canonical store directory and target agent directories reside on local filesystems that support atomic same-directory rename(2) and std::fs::File advisory locking."
    if_broken = "Concurrent PatchBay instances could race on store mutations, or cross-device renames could fail mid-write leaving partial target updates."
}

ael.Assumption("single_user_local_fs_trust") {
    title = "Single-user local HOME trust model"
    statement = "The user's local home directory is not concurrently manipulated by a privileged adversarial process exploiting TOCTOU races between symlink_metadata checks and subsequent opens."
    if_broken = "A hostile local process racing between symlink_metadata and file open could redirect a write outside the intended target directory."
}

# --- Tradeoffs ---

ael.Tradeoff("symlink_vs_copy_sync") {
    title = "Skill symlink vs. directory copy sync strategy"
    statement = "Defaulting skills to symlinks gives zero-copy live updates at the cost of symlink sensitivity, while copy mode isolates plain directories at the cost of explicit re-sync and tree hashing."
    rationale = "Per-agent SyncStrategy lets users default to lightweight symlinks while opting into Copy mode for agents or environments that dislike symlinked skill folders."
    via = [
        ref.component("core_engine").config("sync_strategy")
        ref.component("adapters").operation("plan_store_sync")
    ]
    sides = [
        ael.TradeoffSide {
            item = ref.requirement("canonical_skill_and_prompt_sync")
            direction = "improves"
            explanation = "Symlink mode reflects edits in ~/.config/patchbay/skills/ immediately without duplicating files on disk."
        }
        ael.TradeoffSide {
            item = ref.invariant("path_and_symlink_safety")
            direction = "degrades"
            explanation = "Symlinks require extra care around dangling links, symlinked ancestors, and agent canonicalization compared to self-contained directory copies."
        }
    ]
}

ael.Tradeoff("precheck_and_backup_overhead") {
    title = "Locking, precondition re-checks, and pre-sync backup overhead"
    statement = "Holding an exclusive lock, re-observing every target before apply, and copying targets into timestamped backups adds disk I/O per sync in exchange for TOCTOU protection and reversible rollback."
    rationale = "Target agent config directories contain precious user-authored prompts and skills, so safety and instant rollback outweigh millisecond-level sync latency."
    via = [
        ref.component("core_engine").operation("apply_sync")
        ref.component("core_engine").operation("rollback_sync")
    ]
    sides = [
        ael.TradeoffSide {
            item = ref.invariant("never_clobber_unmanaged_targets")
            direction = "improves"
            explanation = "Re-verifying expected_before and capturing full pre-sync snapshots prevents silent clobbering and enables deterministic reverse restoration."
        }
        ael.TradeoffSide {
            item = ref.invariant("non_blocking_ui_thread")
            direction = "degrades"
            explanation = "Backup I/O and tree hashing take noticeable wall-clock time, requiring an off-UI-thread worker to keep Rune frames responsive."
        }
    ]
}

# --- Cross-component Flows ---

ael.Flow("safe_sync_pipeline") {
    mode = "pipeline"
    title = "Safe diff-and-apply sync pipeline"
    statement = "Renders desired agent targets, computes a deterministic read-only SyncPlan with unified diffs, and atomically applies approved changes with pre-sync backup and automatic reverse rollback on mid-apply failure."
    trigger = ref.component("adapters").operation("plan_store_sync")
    steps = [
        ael.Step(ref.component("adapters").operation("plan_store_sync")) {
            action = "Load canonical store snapshot and manifest, render per-agent skills and prompts, emit limit/shadow warnings, and compute deterministic SyncPlan."
        }
        ael.Step(ref.component("core_engine").operation("apply_sync")) {
            action = "Reject blocking conflicts, acquire exclusive store.lock, verify expected_before preconditions, capture pre-sync snapshot, execute atomic ops, and commit manifest.toml."
            on_error = ref.flow("sync_rollback_recovery")
        }
    ]
    effects = ael.EffectSpec {
        has = ["io", "blocking"]
        forbids = ["unsafe"]
    }
    satisfies = [ref.requirement("canonical_skill_and_prompt_sync")]
    preserves = [
        ref.invariant("never_clobber_unmanaged_targets")
        ref.invariant("deterministic_plan_and_render")
    ]
}

ael.Flow("sync_rollback_recovery") {
    mode = "recovery"
    title = "Sync snapshot rollback recovery"
    statement = "Restores target files, symlinks, directories, and manifest.toml from a retained timestamped backup snapshot after verifying post-sync drift and capturing a pre-rollback safety snapshot."
    trigger = ref.component("core_engine").operation("rollback_sync")
    recovers = [
        ref.component("core_engine").state("sync_manifest")
        ref.component("core_engine").state("sync_backups")
    ]
    steps = [
        ael.Step(ref.component("core_engine").operation("rollback_sync")) {
            action = "Lock store exclusively, load snapshot.toml, verify post-sync drift unless forced, capture pre-rollback safety snapshot, restore target records in reverse order, and commit restored manifest.toml."
        }
    ]
    effects = ael.EffectSpec {
        has = ["io", "blocking"]
        forbids = ["unsafe"]
    }
    satisfies = [ref.requirement("canonical_skill_and_prompt_sync")]
    preserves = [ref.invariant("never_clobber_unmanaged_targets")]
}

# --- External & Internal Component Graph ---

ael.Component("std_fs") {
    title = "Rust Filesystem API (std::fs)"
    statement = "Direct OS filesystem operations via Rust's std::fs module."
    external = True
    runtime = "rust_stdlib"
}

ael.Component("core") {
    title = "PatchBay Core"
    statement = "Canonical domain model, local store, and deterministic atomic sync engine."
    runtime = "in_process_rust_crate"
    forbids = [
        ael.Forbid(ref.component("adapters")) {
            per = [ref.decision("agent_adapter_encapsulation")]
            reason = "Core defines agent-agnostic domain, store, and sync primitives; agent-specific target mapping lives in adapters."
        }
        ael.Forbid(ref.component("cli")) {
            reason = "CLI is a thin shell over core and adapters; core must stay UI- and CLI-agnostic."
        }
        ael.Forbid(ref.component("app")) {
            reason = "Desktop UI is a thin shell over core and adapters; core must stay UI-agnostic."
        }
        ael.Forbid(ref.component("lint")) {
            reason = "Workspace AST linter is standalone development tooling with no runtime role in core."
        }
    ]
}

ael.Component("core_model") {
    parent = ref.component("core")
    title = "Core Domain Model & Parsers"
    statement = "Pure domain types, slug validation, path layouts, and Markdown/frontmatter/TOML codecs with no filesystem I/O."
    runtime = "in_process_rust_module"
    forbids = [
        ael.Forbid(ref.component("core_engine")) {
            reason = "Domain types, path layouts, and codecs stay a pure leaf free of store locking and sync side effects."
        }
        ael.Forbid(ref.component("std_fs")) {
            reason = "Pure domain model and parsers must perform zero filesystem I/O."
        }
    ]
    preserves = [ref.invariant("path_and_symlink_safety")]
}

ael.Component("core_engine") {
    parent = ref.component("core")
    title = "Core Store & Sync Engine"
    statement = "Durable canonical store, advisory locking, deterministic sync planning, unified diffing, atomic apply, manifest tracking, backups, and rollback."
    runtime = "in_process_rust_module"
    implements = [ref.interface("store_schema_v1")]
    uses = [
        ael.Use(ref.component("core_model")) {
            purpose = "Use canonical domain types, PathContext layouts, slugs, errors, and TOML/frontmatter codecs."
        }
        ael.Use(ref.component("std_fs")) {
            purpose = "Execute advisory file locks, atomic writes, target observation, backups, and rollback mutations."
        }
    ]
    satisfies = [ref.requirement("canonical_skill_and_prompt_sync")]
    preserves = [
        ref.invariant("never_clobber_unmanaged_targets")
        ref.invariant("path_and_symlink_safety")
        ref.invariant("deterministic_plan_and_render")
    ]
}

ael.Component("adapters") {
    title = "Agent Adapters"
    statement = "Per-agent target mapping, read-only discovery, non-destructive import, and prompt rendering for Antigravity, OpenCode, and Kiro."
    runtime = "in_process_rust_crate"
    implements = [ref.interface("agent_adapter_contract")]
    uses = [
        ael.Use(ref.component("core_model")) {
            purpose = "Map AgentId, Scope, PathContext, slugs, and prompt frontmatter into agent-specific targets."
        }
        ael.Use(ref.component("core_engine")) {
            purpose = "Read PatchbayStore snapshots/manifests, import into canonical store, and plan syncs."
        }
        ael.Use(ref.component("std_fs")) {
            purpose = "Inspect agent config roots, symlinks, skill trees, and prompt files during discovery and rendering."
        }
    ]
    forbids = [
        ael.Forbid(ref.component("cli")) {
            reason = "Adapters are a reusable library consumed by both CLI and desktop app."
        }
        ael.Forbid(ref.component("app")) {
            reason = "Adapters must remain decoupled from the Rune desktop frontend."
        }
        ael.Forbid(ref.component("lint")) {
            reason = "Workspace AST linter is standalone development tooling."
        }
    ]
    satisfies = [
        ref.requirement("canonical_skill_and_prompt_sync")
        ref.requirement("non_destructive_discovery_and_import")
    ]
    preserves = [
        ref.invariant("never_clobber_unmanaged_targets")
        ref.invariant("deterministic_plan_and_render")
    ]
}

ael.Component("cli") {
    title = "PatchBay CLI"
    statement = "Thin command-line interface exposing read-only inspection and explicit import, sync, and rollback workflows."
    runtime = "rust_cli_binary"
    uses = [
        ael.Use(ref.component("core_model")) {
            purpose = "Construct PathContext, Scope, and AgentId filters from CLI flags."
        }
        ael.Use(ref.component("core_engine")) {
            purpose = "Invoke PatchbayStore sync apply, rollback, and backup listing."
        }
        ael.Use(ref.component("adapters")) {
            purpose = "Run discovery, workspace inspection, import, and sync planning."
        }
    ]
    forbids = [
        ael.Forbid(ref.component("app")) {
            reason = "CLI must not depend on the Rune desktop GUI runtime."
        }
        ael.Forbid(ref.component("lint")) {
            reason = "CLI must not depend on workspace AST linting tooling."
        }
        ael.Forbid(ref.component("std_fs")) {
            reason = "CLI is a thin shell over core and adapters; all filesystem access must stay inside core_engine and adapters."
        }
    ]
    satisfies = [ref.requirement("cli_and_desktop_parity")]
}

ael.Component("app") {
    title = "PatchBay Desktop App"
    statement = "Native Rune desktop control plane decoupling a single-threaded UI frame pipeline from an off-thread filesystem worker."
    runtime = "desktop_rune_app"
    forbids = [
        ael.Forbid(ref.component("cli")) {
            reason = "Desktop app invokes core and adapters directly via its background worker rather than the CLI shell."
        }
        ael.Forbid(ref.component("lint")) {
            reason = "Desktop app must not depend on workspace AST linting tooling."
        }
    ]
    satisfies = [ref.requirement("cli_and_desktop_parity")]
}

ael.Component("app_ui") {
    parent = ref.component("app")
    title = "Desktop UI & State"
    statement = "Single-threaded Rune views, widgets, and explicit UI state machines operating solely on immutable snapshots and worker commands."
    runtime = "rune_ui_thread"
    consumes = [ref.interface("worker_protocol")]
    uses = [
        ael.Use(ref.component("core_model")) {
            purpose = "Display AgentId, ResourceKind, Slug, SyncStrategy, and construct initial PathContext."
        }
        ael.Use(ref.component("core_engine")) {
            purpose = "Display SyncOpCategory classifications in the Review view."
        }
        ael.Use(ref.component("app_worker")) {
            via = [ref.interface("worker_protocol")]
            purpose = "Queue asynchronous Commands and render immutable AppSnapshots and live prompt previews."
        }
    ]
    forbids = [
        ael.Forbid(ref.component("adapters")) {
            per = [ref.decision("off_thread_immutable_snapshots")]
            reason = "UI thread must never invoke agent discovery, import, or rendering directly; all adapter work runs on app_worker."
        }
        ael.Forbid(ref.component("std_fs")) {
            per = [ref.decision("off_thread_immutable_snapshots")]
            reason = "Rune runs a single-threaded frame pipeline; all disk I/O must stay off the UI thread in app_worker."
        }
    ]
    preserves = [ref.invariant("non_blocking_ui_thread")]
}

ael.Component("app_worker") {
    parent = ref.component("app")
    title = "Desktop Background Worker & Snapshots"
    statement = "Off-UI-thread worker engine and immutable snapshot builder executing all disk I/O, discovery, store mutations, sync, and rollback."
    runtime = "background_os_thread"
    implements = [ref.interface("worker_protocol")]
    uses = [
        ael.Use(ref.component("core_model")) {
            purpose = "Use PathContext, Scope, AgentId, Slug, and prompt parsing/rendering helpers."
        }
        ael.Use(ref.component("core_engine")) {
            purpose = "Execute PatchbayStore mutations, sync apply, and rollback on the background thread."
        }
        ael.Use(ref.component("adapters")) {
            purpose = "Run workspace inspection, discovery, targeted skill import, sync planning, and prompt rendering."
        }
        ael.Use(ref.component("std_fs")) {
            purpose = "Read SKILL.md previews when assembling immutable AppSnapshots off the UI thread."
        }
    ]
    forbids = [
        ael.Forbid(ref.component("app_ui")) {
            per = [ref.decision("off_thread_immutable_snapshots")]
            reason = "Background worker communicates one-way via immutable AppSnapshots and WorkerEvents and never imports UI views or state."
        }
    ]
    preserves = [ref.invariant("non_blocking_ui_thread")]
}

ael.Component("lint") {
    title = "Workspace State-Machine Linter"
    statement = "Custom syn-based AST linter enforcing explicit state enums and rejecting implicit boolean/Option state machines across workspace crates."
    runtime = "rust_cli_binary"
    uses = [
        ael.Use(ref.component("std_fs")) {
            purpose = "Walk workspace crate source files and read Rust source text for syn AST analysis."
        }
    ]
    forbids = [
        ael.Forbid(ref.component("core")) {
            reason = "Static AST linter stays independent of runtime crates so it can lint them cleanly."
        }
        ael.Forbid(ref.component("adapters")) {
            reason = "Static AST linter stays independent of runtime crates."
        }
        ael.Forbid(ref.component("cli")) {
            reason = "Static AST linter stays independent of runtime crates."
        }
        ael.Forbid(ref.component("app")) {
            reason = "Static AST linter stays independent of runtime crates."
        }
    ]
}

# --- Component Ownership & System-wide Verifier Bindings ---

impl.Bind(ref.component("std_fs")) {
    packages = ["fs", "std::fs"]
}

impl.Bind(ref.component("core_model")) {
    owns = [
        impl.glob("crates/patchbay-core/src/error.rs"),
        impl.glob("crates/patchbay-core/src/frontmatter.rs"),
        impl.glob("crates/patchbay-core/src/model.rs"),
        impl.glob("crates/patchbay-core/src/paths.rs"),
        impl.glob("crates/patchbay-core/src/prompt.rs"),
        impl.glob("crates/patchbay-core/src/skill.rs"),
        impl.glob("crates/patchbay-core/src/slug.rs"),
        impl.glob("crates/patchbay-core/src/toml_util.rs"),
    ]
}

impl.Bind(ref.component("core_engine")) {
    owns = [
        impl.glob("crates/patchbay-core/src/lib.rs"),
        impl.glob("crates/patchbay-core/src/store/**"),
        impl.glob("crates/patchbay-core/src/sync/**"),
    ]
}

impl.Bind(ref.component("adapters")) {
    owns = [
        impl.glob("crates/patchbay-adapters/src/**"),
    ]
}

impl.Bind(ref.component("cli")) {
    owns = [
        impl.glob("crates/patchbay-cli/src/**"),
    ]
}

impl.Bind(ref.component("app_ui")) {
    owns = [
        impl.glob("crates/patchbay-app/src/main.rs"),
        impl.glob("crates/patchbay-app/src/state/**"),
        impl.glob("crates/patchbay-app/src/ui/**"),
    ]
}

impl.Bind(ref.component("app_worker")) {
    owns = [
        impl.glob("crates/patchbay-app/src/worker/**"),
        impl.glob("crates/patchbay-app/src/snapshot/**"),
    ]
}

impl.Bind(ref.component("lint")) {
    owns = [
        impl.glob("crates/patchbay-lint/src/**"),
    ]
}

impl.Bind(ref.invariant("never_clobber_unmanaged_targets")) {
    verified_by = [
        impl.symbol("unmanaged_file_collision_blocks_until_approved_and_rollback_restores_it", purpose = "Verifies unmanaged files block sync until explicitly approved and rollback restores them.")
        impl.symbol("end_to_end_sync_and_rollback_across_all_three_agents_preserves_unmanaged_symlinks", purpose = "Verifies unmanaged Kiro steering symlinks survive full sync and rollback.")
    ]
}

impl.Bind(ref.invariant("path_and_symlink_safety")) {
    verified_by = [
        impl.symbol("slug_validation_accepts_and_rejects_expected_values", purpose = "Verifies slug validation rejects path separators, traversal, and overlong names.")
        impl.symbol("create_skill_from_dir_resolves_top_level_symlink_but_rejects_nested_symlinks", purpose = "Verifies safe tree copy rejects nested symlinks.")
        impl.symbol("nested_symlink_in_target_dir_blocks_at_plan_time_for_adopt_and_remove", purpose = "Verifies target nested symlinks block adopt/remove at plan time.")
    ]
}

impl.Bind(ref.invariant("deterministic_plan_and_render")) {
    verified_by = [
        impl.symbol("plan_and_apply_is_idempotent_with_zero_spurious_diffs", purpose = "Verifies repeated planning after sync yields zero spurious diffs.")
        impl.symbol("settings_and_catalog_toml_are_deterministic_and_corrupt_files_are_never_overwritten", purpose = "Verifies config.toml and catalog.toml serialize deterministically.")
    ]
}

impl.Bind(ref.invariant("non_blocking_ui_thread")) {
    verified_by = [
        impl.symbol("scan_toggle_import_apply_and_rollback", purpose = "Verifies worker executes scan/toggle/import/apply/rollback off the UI thread and emits immutable snapshots.")
        impl.symbol("disconnected_worker_clears_busy_and_reports_error", purpose = "Verifies UI handles disconnected worker without deadlocking.")
    ]
}

impl.Bind(ref.constraint("scope_modeled_upfront")) {
    verified_by = [
        impl.symbol("global_and_project_scopes_are_isolated_and_detect_collisions", purpose = "Verifies Scope::Global and Scope::Project isolation and collision checks.")
    ]
}

impl.Bind(ref.constraint("explicit_state_machines")) {
    verified_by = [
        impl.symbol("workspace_has_no_implicit_state_machines", purpose = "Runs patchbay-lint across all workspace crates during cargo test.")
    ]
}
