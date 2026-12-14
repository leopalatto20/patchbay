import ael
import ael.impl
import ael.ref
import ext

# =============================================================================
# Desktop App Subsystem (app_worker [R3] & app_ui [R2])
# =============================================================================

# --- Constraints ---

ael.Constraint("no_unsafe_in_app") {
    category = "security"
    title = "Forbid unsafe Rust in patchbay-app"
    statement = "crates/patchbay-app/src/main.rs declares #![forbid(unsafe_code)] so neither the UI thread nor worker contains unsafe blocks."
    scope = [ref.component("app_ui"), ref.component("app_worker")]
}

ael.Constraint("rune_key_no_slash") {
    category = "platform"
    title = "No '/' characters in Rune element keys"
    statement = "Rune interprets '/' as a key-path separator; any interactive element key derived from a filesystem path must be sanitized via row_key()."
    scope = [ref.component("app_ui"), ref.component("app_worker")]
}

# --- Cross-Thread Interface ---

ael.Interface("worker_protocol") {
    mechanism = "stream"
    delivery = "FIFO ordered std::sync::mpsc channels carrying numbered Commands to the worker thread and WorkerEvents (Started / Finished with Arc<AppSnapshot>) back, waking Rune via Waker."
    title = "UI-to-Worker Command & Snapshot Protocol"
    statement = "Asynchronous message-passing contract decoupling the single-threaded Rune UI frame pipeline from the background OS worker thread."
    preserves = [
        ref.invariant("non_blocking_ui_thread")
        ref.invariant("optimistic_plan_apply_guard")
    ]
}

# --- App-local Invariants ---

ael.Invariant("optimistic_plan_apply_guard") {
    category = "safety"
    title = "Optimistic-concurrency plan ID guard on desktop ApplySync"
    statement = "Desktop ApplySync recomputes the live SyncPlan and refuses to mutate disk unless SyncStagingState is Ready with an exact match on both expected_plan_id and the staged SyncPlan."
    scope = [ref.component("app_worker")]
}

# --- States ---

ael.State(ref.component("app_worker"), "sync_staging") {
    form = "model"
    persistence = "memory"
    access = "owner_only"
    concurrency = "single_owner"
    phases = ["unscanned", "clean", "blocked", "ready"]
    transitions = [
        ael.Transition {
            from = "unscanned"
            to = "clean"
            via = [ref.component("app_worker").operation("run_command")]
            condition = "refresh computes zero ops and zero blocking conflicts"
        }
        ael.Transition {
            from = "unscanned"
            to = "blocked"
            via = [ref.component("app_worker").operation("run_command")]
            condition = "refresh detects one or more blocking SyncConflicts"
        }
        ael.Transition {
            from = "unscanned"
            to = "ready"
            via = [ref.component("app_worker").operation("run_command")]
            condition = "refresh computes pending ops with zero conflicts and assigns plan_id"
        }
        ael.Transition {
            from = "blocked"
            to = "ready"
            via = [ref.component("app_worker").operation("run_command")]
            condition = "user approves unmanaged conflicts via ApproveUnmanaged and refresh yields zero conflicts"
        }
        ael.Transition {
            from = "blocked"
            to = "clean"
            via = [ref.component("app_worker").operation("run_command")]
            condition = "blocking conflicts resolved externally or via Rescan with no pending ops"
        }
        ael.Transition {
            from = "ready"
            to = "clean"
            via = [ref.component("app_worker").operation("apply_staged_sync")]
            condition = "staged plan matches expected_plan_id and applies cleanly"
        }
        ael.Transition {
            from = "ready"
            to = "blocked"
            via = [ref.component("app_worker").operation("run_command")]
            condition = "subsequent refresh detects new blocking conflicts"
        }
        ael.Transition {
            from = "clean"
            to = "ready"
            via = [ref.component("app_worker").operation("run_command")]
            condition = "user toggles, edits, or imports canonical resources creating pending sync ops"
        }
        ael.Transition {
            from = "clean"
            to = "blocked"
            via = [ref.component("app_worker").operation("run_command")]
            condition = "external target collision or drift appears on refresh"
        }
        ael.Transition {
            from = "clean"
            to = "unscanned"
            via = [ref.component("app_worker").operation("run_command")]
            condition = "ApproveUnmanaged received while Clean resets staging before refresh"
        }
    ]
    title = "Worker Sync Staging State Machine"
    statement = "Explicit enum (SyncStagingState) tracking discovery report, per-path unmanaged approvals, and the staged plan_id + SyncPlan on the worker thread."
    preserves = [ref.invariant("optimistic_plan_apply_guard")]
}

ael.State(ref.component("app_worker"), "published_snapshot") {
    form = "cache"
    persistence = "memory"
    access = "shared_read"
    concurrency = "immutable"
    derived_from = ref.component("core_engine").state("canonical_store")
    invalidation = "Replaced wholesale with a newly constructed Arc<AppSnapshot> after every completed worker Command and sent to app_ui in WorkerEvent::Finished."
    consistency = "point-in-time snapshot per completed command"
    title = "Published Immutable AppSnapshot"
    statement = "Reference-counted immutable view model (Arc<AppSnapshot>) containing agent status, canonical/unmanaged cards, review diffs, and retained backups for zero-I/O UI rendering."
    preserves = [ref.invariant("non_blocking_ui_thread")]
}

ael.State(ref.component("app_ui"), "worker_status") {
    form = "model"
    persistence = "memory"
    access = "owner_only"
    concurrency = "single_owner"
    phases = ["idle", "busy"]
    transitions = [
        ael.Transition {
            from = "idle"
            to = "busy"
            via = [ref.component("app_ui").operation("poll_and_dispatch")]
            condition = "UI enqueues a Command (inflight becomes NonZeroUsize(1))"
        }
        ael.Transition {
            from = "busy"
            to = "idle"
            via = [ref.component("app_ui").operation("poll_and_dispatch")]
            condition = "last inflight command completes or worker disconnects"
        }
    ]
    title = "UI Worker Activity State"
    statement = "Explicit WorkerStatus enum using NonZeroUsize inflight count so Busy with 0 inflight commands or Idle with an active Activity is unrepresentable."
}

# --- Worker Operations ---

ext.WorkerHandoff(ref.component("app_worker"), "run_command") {
    interface = ref.interface("worker_protocol")
    executor = "background_os_thread"
    handoff_channel = "rune::task::serve over std::sync::mpsc::channel + Rune Waker"
    panic_isolated = True
    title = "Execute worker command and refresh snapshot"
    statement = "Runs a queued Command inside panic::catch_unwind on the patchbay-worker thread, refreshes the WorkspaceSnapshot and immutable AppSnapshot, emits WorkerEvent::Finished, and wakes Rune."
    calls = [
        ref.component("adapters").operation("discover_workspace")
        ref.component("adapters").operation("import_discovered")
        ref.component("core_engine").operation("mutate_store")
        ref.component("core_engine").operation("rollback_sync")
        ref.component("app_worker").operation("apply_staged_sync")
    ]
    reads = [ref.component("app_worker").state("sync_staging")]
    writes = [
        ref.component("app_worker").state("sync_staging")
        ref.component("app_worker").state("published_snapshot")
    ]
    effects = ael.EffectSpec {
        has = ["io", "blocking"]
        forbids = ["unsafe"]
    }
    post = [
        "Worker panics never crash the UI process; they return Notice::Error alongside the last good Arc<AppSnapshot>."
        "Rescan clears previously staged unmanaged path approvals."
    ]
    preserves = [ref.invariant("non_blocking_ui_thread")]
}

ext.WorkerHandoff(ref.component("app_worker"), "apply_staged_sync") {
    interface = ref.interface("worker_protocol")
    executor = "background_os_thread"
    handoff_channel = "Command::ApplySync { expected_plan_id } -> WorkerEvent::Finished"
    panic_isolated = True
    title = "Apply staged sync plan with optimistic plan_id check"
    statement = "Re-plans sync from current disk state, verifies the staged SyncStagingState::Ready matches expected_plan_id and the exact SyncPlan, applies via PatchbayStore, and clears staged approvals."
    calls = [
        ref.component("adapters").operation("plan_store_sync")
        ref.component("core_engine").operation("apply_sync")
    ]
    reads = [ref.component("app_worker").state("sync_staging")]
    writes = [ref.component("app_worker").state("sync_staging")]
    effects = ael.EffectSpec {
        has = ["io", "blocking"]
        forbids = ["unsafe"]
    }
    pre = ["User reviewed the plan corresponding to expected_plan_id in the Review view."]
    post = [
        "If disk or canonical state changed since preview, returns 'Plan changed; review again' without mutating targets."
        "On successful apply, clears staged unmanaged approvals."
    ]
    errors = {
        StalePlan = "Returned when expected_plan_id or recomputed SyncPlan differs from staged Ready plan."
        ConflictBlocked = "Returned when recomputed plan has blocking conflicts."
    }
    preserves = [ref.invariant("optimistic_plan_apply_guard")]
}

ael.Operation(ref.component("app_worker"), "render_live_preview") {
    title = "Render live unsaved prompt preview in memory"
    statement = "Purely renders live single-file (Antigravity/OpenCode) and multi-file (Kiro) prompt previews by overlaying an unsaved editor draft onto the immutable PromptCard list without touching disk."
    reads = [ref.component("app_worker").state("published_snapshot")]
    effects = ael.EffectSpec {
        has = ["allocates"]
        forbids = ["io", "blocking", "unsafe"]
    }
    post = ["Performs zero filesystem I/O and reflects unsaved editor drafts immediately."]
    preserves = [ref.invariant("non_blocking_ui_thread")]
}

# --- UI Operations ---

ext.WorkerHandoff(ref.component("app_ui"), "poll_and_dispatch") {
    interface = ref.interface("worker_protocol")
    executor = "rune_ui_thread"
    handoff_channel = "Worker::send + non-blocking Worker::try_recv in state::poll"
    title = "Non-blocking UI worker dispatch and event drain"
    statement = "Installs the Rune waker on setup, enqueues initial Rescan and user Commands, and drains WorkerEvents via non-blocking try_recv during Rune poll ticks."
    reads = [
        ref.component("app_worker").state("published_snapshot")
        ref.component("app_ui").state("worker_status")
    ]
    writes = [ref.component("app_ui").state("worker_status")]
    effects = ael.EffectSpec {
        has = ["allocates"]
        forbids = ["io", "blocking", "unsafe"]
    }
    post = [
        "Never blocks the Rune UI thread waiting on worker I/O."
        "Failed startup connection never queues outbox commands; worker disconnect clears Busy status and reports an error notice."
    ]
    preserves = [ref.invariant("non_blocking_ui_thread")]
}

ael.Operation(ref.component("app_ui"), "render_view") {
    title = "Render Rune desktop views from immutable state"
    statement = "Builds the Skills, Prompts, and Review Rune widget trees purely from UI State and Arc<AppSnapshot>, assigning stable accessible keys with no '/' separators."
    calls = [ref.component("app_worker").operation("render_live_preview")]
    reads = [
        ref.component("app_worker").state("published_snapshot")
        ref.component("app_ui").state("worker_status")
    ]
    effects = ael.EffectSpec {
        has = ["allocates"]
        forbids = ["io", "blocking", "unsafe"]
    }
    post = ["All interactive elements carry stable .key(...), .role(...), and .label(...) attributes without '/' in keys."]
    satisfies = [ref.requirement("cli_and_desktop_parity")]
    preserves = [ref.invariant("non_blocking_ui_thread")]
}

# --- App Decisions ---

ael.Decision("off_thread_immutable_snapshots") {
    title = "Decouple Rune UI thread from disk I/O via background worker and immutable snapshots"
    statement = "Run all filesystem discovery, store mutations, sync planning, apply, and rollback on a dedicated background OS thread (app_worker) and publish immutable Arc<AppSnapshot> values to the single-threaded Rune UI (app_ui)."
    rationale = "Rune executes a single-threaded frame pipeline (RuntimeCore), so performing blocking filesystem scans or backups on the UI thread would freeze rendering and input."
    motivated_by = [ref.invariant("non_blocking_ui_thread")]
    governs = [
        ref.component("app_ui")
        ref.component("app_worker")
        ref.interface("worker_protocol")
    ]
    rejected_alternatives = {
        ui_thread_blocking_io = "Calling PatchbayStore or adapters directly inside Rune event handlers stalls the single-threaded UI frame pipeline."
    }
}

# --- App Bindings ---

impl.Bind(ref.interface("worker_protocol")) {
    code = [
        impl.symbol("Command", file = "crates/patchbay-app/src/worker/mod.rs")
        impl.symbol("WorkerEvent")
        impl.symbol("AppSnapshot")
    ]
}

impl.Bind(ref.component("app_worker").state("sync_staging")) {
    code = [impl.symbol("SyncStagingState")]
}

impl.Bind(ref.component("app_worker").state("published_snapshot")) {
    code = [impl.symbol("AppSnapshot")]
}

impl.Bind(ref.component("app_ui").state("worker_status")) {
    code = [impl.symbol("WorkerStatus")]
}

impl.Bind(ref.component("app_worker").operation("run_command")) {
    code = [impl.symbol("Worker::spawn", file = "crates/patchbay-app/src/worker/mod.rs")]
    verified_by = [
        impl.symbol("scan_toggle_import_apply_and_rollback")
        impl.symbol("errors_are_reported_without_losing_the_snapshot")
    ]
}

impl.Bind(ref.component("app_worker").operation("apply_staged_sync")) {
    code = [impl.symbol("Engine::apply", file = "crates/patchbay-app/src/worker/engine.rs")]
    verified_by = [
        impl.symbol("apply_rejects_stale_plan_when_disk_changes_and_rescan_clears_approvals")
        impl.symbol("unmanaged_target_conflict_can_be_approved")
    ]
}

impl.Bind(ref.component("app_worker").operation("render_live_preview")) {
    code = [
        impl.symbol("render_live_single_file")
        impl.symbol("render_live_kiro_files")
    ]
    verified_by = [impl.symbol("prompts_live_preview_per_agent_and_24kb_warning")]
}

impl.Bind(ref.component("app_ui").operation("poll_and_dispatch")) {
    code = [
        impl.symbol("setup")
        impl.symbol("poll")
        impl.symbol("State::drain_worker", file = "crates/patchbay-app/src/state/mod.rs")
    ]
    verified_by = [
        impl.symbol("disconnected_worker_clears_busy_and_reports_error")
        impl.symbol("startup_failed_connection_never_queues_outbox_commands")
    ]
}

impl.Bind(ref.component("app_ui").operation("render_view")) {
    code = [impl.symbol("view", file = "crates/patchbay-app/src/ui/mod.rs")]
    verified_by = [
        impl.symbol("review_apply_and_rollback_end_to_end_with_worker")
        impl.symbol("prompts_create_edit_reorder_toggle_and_delete")
        impl.symbol("sidebar_navigates_between_views")
    ]
}

impl.Bind(ref.invariant("optimistic_plan_apply_guard")) {
    verified_by = [
        impl.symbol("apply_rejects_stale_plan_when_disk_changes_and_rescan_clears_approvals")
    ]
}

impl.Bind(ref.constraint("rune_key_no_slash")) {
    verified_by = [impl.symbol("review_groups_by_agent_previews_diffs_and_resolves_conflicts")]
}
