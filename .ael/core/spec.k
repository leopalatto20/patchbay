import ael
import ael.impl
import ael.ref
import ext

# =============================================================================
# Core Subsystem (core_model [R1/R2] & core_engine [R4])
# =============================================================================

# --- Durable Format Interface (R4) ---

ael.Interface("store_schema_v1") {
    mechanism = "format"
    compatibility = "schema_version = 1 with #[serde(deny_unknown_fields)] across config.toml, catalog.toml, scope.toml, manifest.toml, and snapshot.toml; ManagedEntryWire preserves flat TOML compatibility while rejecting mismatched entry_kind/payload combinations."
    title = "PatchBay Durable TOML Schema v1"
    statement = "Versioned on-disk TOML formats for canonical store configuration, per-scope catalog, sync manifest, and backup snapshots."
    preserves = [
        ref.invariant("manifest_schema_integrity")
        ref.invariant("deterministic_plan_and_render")
    ]
}

# --- Core-local Invariants ---

ael.Invariant("manifest_schema_integrity") {
    category = "safety"
    title = "Manifest wire-variant and corrupt-file integrity"
    statement = "manifest.toml deserialization rejects mismatched entry_kind vs. content_hash/symlink_target fields, and corrupt config/catalog/manifest TOML files fail loudly without being silently overwritten."
    scope = [ref.component("core_engine")]
}

ael.Invariant("atomic_pre_backed_up_sync") {
    category = "safety"
    title = "Transactional pre-backed-up atomic sync apply"
    statement = "apply_sync_plan rejects plans with unresolved conflicts, re-verifies every op's expected_before precondition under an exclusive store lock, captures a complete pre-sync backup snapshot before touching any target, writes via temp-file-then-rename, and rolls back mutated targets in reverse order if a mid-apply op fails."
    scope = [ref.component("core_engine")]
    assumes = [ref.assumption("same_filesystem_atomic_rename")]
}

ael.Invariant("rollback_drift_protection") {
    category = "safety"
    title = "Rollback drift gate and pre-rollback safety backup"
    statement = "rollback_sync refuses to restore when any target drifted after the backup unless rollback_force_drift=true, and captures a pre-rollback safety snapshot before mutating targets when rollback_safety_backup=true."
    scope = [ref.component("core_engine")]
    when = [
        ael.ConfigGate {
            config = ref.component("core_engine").config("rollback_force_drift")
            any_of = ["false"]
        }
        ael.ConfigGate {
            config = ref.component("core_engine").config("rollback_safety_backup")
            any_of = ["true"]
        }
    ]
}

# --- Configurations ---

ael.Config(ref.component("core_engine"), "sync_strategy") {
    set_at = "dynamic"
    values = ["symlink", "copy"]
    default = "symlink"
    title = "Per-agent skill sync strategy"
    statement = "Controls whether skills are synced to an agent as symlinks into the canonical store or as copied directories."
}

ael.Config(ref.component("core_engine"), "plan_adopt_unmanaged") {
    set_at = "dynamic"
    values = ["false", "true"]
    default = "false"
    title = "Adopt unmanaged targets (--adopt / approved_unmanaged)"
    statement = "Controls whether plan_sync treats an existing unmanaged file/directory at a desired target path as a blocking UnmanagedExists conflict (false) or plans an explicit adoption op (true)."
}

ael.Config(ref.component("core_engine"), "plan_force_drift") {
    set_at = "dynamic"
    values = ["false", "true"]
    default = "false"
    title = "Allow overwriting drifted managed targets (--force)"
    statement = "Controls whether plan_sync blocks on locally drifted managed targets (false) or plans overwriting them (true)."
}

ael.Config(ref.component("core_engine"), "rollback_safety_backup") {
    set_at = "dynamic"
    values = ["true", "false"]
    default = "true"
    title = "Capture pre-rollback safety snapshot"
    statement = "Controls whether rollback_sync saves a pre-rollback snapshot of current target state before restoring the requested backup."
}

ael.Config(ref.component("core_engine"), "rollback_force_drift") {
    set_at = "dynamic"
    values = ["false", "true"]
    default = "false"
    title = "Force rollback across drifted targets (--force)"
    statement = "Controls whether rollback_sync aborts with RollbackDrift when post-sync target state no longer matches expected_after (false) or restores anyway (true)."
}

# --- States ---

ael.State(ref.component("core_engine"), "canonical_store") {
    form = "store"
    persistence = "disk"
    access = "owner_only"
    concurrency = "rwlock"
    consistency = "serialized via advisory File::lock on store.lock"
    title = "Canonical PatchBay Store"
    statement = "Authoritative local store (~/.config/patchbay/) containing config.toml, per-scope catalog.toml, canonical skills/<slug>/ directories, and prompts/<slug>.md files."
    preserves = [
        ref.invariant("manifest_schema_integrity")
        ref.invariant("path_and_symlink_safety")
    ]
}

ael.State(ref.component("core_engine"), "sync_manifest") {
    form = "store"
    persistence = "disk"
    access = "owner_only"
    concurrency = "rwlock"
    consistency = "updated atomically at the end of apply_sync or rollback_sync under exclusive store.lock"
    title = "Per-scope Sync Manifest"
    statement = "Persisted <scope_root>/manifest.toml recording every target path managed by PatchBay together with its tagged ManagedEntryState (File hash, Symlink target, or DirCopy hash)."
    preserves = [
        ref.invariant("never_clobber_unmanaged_targets")
        ref.invariant("manifest_schema_integrity")
    ]
}

ael.State(ref.component("core_engine"), "sync_backups") {
    form = "log"
    persistence = "disk"
    access = "owner_only"
    concurrency = "rwlock"
    consistency = "append-per-apply with newest-first lexical snapshot IDs and bounded retention (default 20)"
    title = "Retained Sync Backup Snapshots"
    statement = "Timestamped pre-sync and pre-rollback snapshot directories under backups/sync/<scope-id>/<snapshot-id>/ holding snapshot.toml and original target payloads."
    preserves = [
        ref.invariant("atomic_pre_backed_up_sync")
        ref.invariant("rollback_drift_protection")
    ]
}

ael.State(ref.component("core_engine"), "apply_pipeline") {
    form = "model"
    persistence = "memory"
    access = "owner_only"
    concurrency = "single_owner"
    phases = ["locked", "verified", "backed_up", "applied", "committed"]
    transitions = [
        ael.Transition {
            from = "locked"
            to = "verified"
            via = [ref.component("core_engine").operation("apply_sync")]
            condition = "plan has zero conflicts, exclusive store.lock held, and every op matches expected_before on disk"
        }
        ael.Transition {
            from = "verified"
            to = "backed_up"
            via = [ref.component("core_engine").operation("apply_sync")]
            condition = "complete pre-sync snapshot written to sync_backups"
        }
        ael.Transition {
            from = "backed_up"
            to = "applied"
            via = [ref.component("core_engine").operation("apply_sync")]
            condition = "all sync ops succeed atomically (otherwise previously mutated ops are restored in reverse)"
        }
        ael.Transition {
            from = "applied"
            to = "committed"
            via = [ref.component("core_engine").operation("apply_sync")]
            condition = "updated manifest.toml written atomically and excess backup snapshots pruned"
        }
    ]
    title = "Transactional Apply Typestate Pipeline"
    statement = "Compile-time Rust typestate chain (LockedApply -> VerifiedApply -> BackedUpApply -> AppliedOps -> ApplyReport) enforcing ordering of locking, precondition checks, backup capture, target mutation, and manifest commit."
    preserves = [ref.invariant("atomic_pre_backed_up_sync")]
}

ael.State(ref.component("core_engine"), "rollback_pipeline") {
    form = "model"
    persistence = "memory"
    access = "owner_only"
    concurrency = "single_owner"
    phases = ["locked", "verified", "safety_backed_up", "restored", "committed"]
    transitions = [
        ael.Transition {
            from = "locked"
            to = "verified"
            via = [ref.component("core_engine").operation("rollback_sync")]
            condition = "exclusive store.lock held, snapshot_id validated against traversal, and no unforced post-sync drift"
        }
        ael.Transition {
            from = "verified"
            to = "safety_backed_up"
            via = [ref.component("core_engine").operation("rollback_sync")]
            condition = "pre-rollback safety snapshot captured (or skipped when rollback_safety_backup=false)"
        }
        ael.Transition {
            from = "safety_backed_up"
            to = "restored"
            via = [ref.component("core_engine").operation("rollback_sync")]
            condition = "recorded target states restored in reverse order"
        }
        ael.Transition {
            from = "restored"
            to = "committed"
            via = [ref.component("core_engine").operation("rollback_sync")]
            condition = "restored manifest.toml written atomically and backup retention pruned"
        }
    ]
    title = "Transactional Rollback Typestate Pipeline"
    statement = "Compile-time Rust typestate chain (LockedRollback -> VerifiedRollback -> SafetyBackedUpRollback -> RestoredRollback -> RollbackReport) enforcing drift verification, safety backup, reverse restoration, and manifest commit."
    preserves = [ref.invariant("rollback_drift_protection")]
}

# --- Core Model Operations (R1/R2 Pure Leaf) ---

ael.Operation(ref.component("core_model"), "resolve_paths") {
    title = "Resolve PathContext and ScopeLayout"
    statement = "Computes canonical store, scope, skill, prompt, manifest, and backup paths purely from an injected PathContext without reading $HOME or touching disk."
    effects = ael.EffectSpec {
        has = ["allocates"]
        forbids = ["io", "blocking", "unsafe"]
    }
    post = [
        "All returned paths are rooted beneath the injected PathContext."
        "Project scopes normalize and deterministically hash their root path into an isolated scope ID."
    ]
    errors = {
        UnsafePath = "Returned when a relative path contains traversal or invalid components."
    }
    preserves = [ref.invariant("path_and_symlink_safety")]
}

ael.Operation(ref.component("core_model"), "validate_slug") {
    title = "Validate and normalize resource slugs"
    statement = "Validates canonical skill and prompt slugs against length limits, allowed ASCII characters, and path-traversal segments."
    effects = ael.EffectSpec {
        has = ["allocates"]
        forbids = ["io", "blocking", "unsafe"]
    }
    post = ["Accepted Slug values are safe single path segments of at most MAX_SLUG_LEN characters."]
    errors = {
        InvalidSlug = "Returned when a slug is empty, too long, or contains disallowed characters or traversal segments."
    }
    preserves = [ref.invariant("path_and_symlink_safety")]
}

ael.Operation(ref.component("core_model"), "parse_markdown") {
    title = "Parse and render skill/prompt Markdown with YAML frontmatter"
    statement = "Parses SKILL.md and prompt module YAML frontmatter, normalizes line endings, and preserves passthrough frontmatter deterministically."
    effects = ael.EffectSpec {
        has = ["allocates"]
        forbids = ["io", "blocking", "unsafe"]
    }
    post = ["Normalized Markdown output uses deterministic LF newlines and preserves unknown passthrough frontmatter keys."]
    errors = {
        FrontmatterError = "Returned on malformed YAML frontmatter or missing required SKILL.md fields."
    }
}

# --- Core Engine Operations (R4 Store & Sync) ---

ael.Operation(ref.component("core_engine"), "load_snapshot") {
    interface = ref.interface("store_schema_v1")
    title = "Load store snapshot and manifest (read-only)"
    statement = "Loads canonical skills, prompts, settings, diagnostics, and manifest.toml under a shared advisory lock without creating or mutating any files."
    reads = [
        ref.component("core_engine").state("canonical_store")
        ref.component("core_engine").state("sync_manifest")
    ]
    effects = ael.EffectSpec {
        has = ["io", "blocking"]
        forbids = ["unsafe"]
    }
    post = [
        "Never creates directories, config.toml, catalog.toml, or manifest.toml when the store is uninitialized."
        "Surfaces non-fatal malformed skill/prompt files as StoreDiagnostics alongside healthy resources."
    ]
    errors = {
        StoreError = "Returned when config.toml, catalog.toml, or manifest.toml is corrupt or contains unsupported schema_version."
    }
    preserves = [ref.invariant("manifest_schema_integrity")]
}

ext.DurableMutation(ref.component("core_engine"), "mutate_store") {
    interface = ref.interface("store_schema_v1")
    title = "Mutate canonical store resources"
    statement = "Creates, updates, toggles, reorders, or deletes canonical skills and prompt modules under an exclusive lock with pre-overwrite resource backups and symlink rejection."
    lock_mode = "exclusive"
    backup_before_write = True
    atomic_write_mechanism = "NamedTempFile in .patchbay-tmp followed by rename + directory fsync"
    rollback_on_error = "Directory swaps rename staged dir in and restore old slot on rename failure; existing resources are backed up before overwrite or delete."
    reads = [ref.component("core_engine").state("canonical_store")]
    writes = [ref.component("core_engine").state("canonical_store")]
    effects = ael.EffectSpec {
        has = ["io", "blocking"]
        forbids = ["unsafe"]
    }
    pre = ["Resource slug is a validated Slug and source trees contain no nested symlinks."]
    post = [
        "Canonical config.toml, catalog.toml, and resource files are written atomically."
        "Corrupt existing TOML files are rejected rather than silently overwritten."
    ]
    errors = {
        AlreadyExists = "Returned when OnConflict::Fail encounters an existing resource."
        SymlinkEncountered = "Returned when a target path or nested skill file is a symlink."
        StoreError = "Returned on I/O, schema, or frontmatter validation errors."
    }
    preserves = [
        ref.invariant("manifest_schema_integrity")
        ref.invariant("path_and_symlink_safety")
    ]
}

ael.Operation(ref.component("core_engine"), "plan_sync") {
    title = "Plan deterministic sync operations and diffs"
    statement = "Compares desired targets against observed on-disk target state and manifest.toml to produce a strictly read-only, deterministically sorted SyncPlan with unified diffs and blocking conflicts."
    reads = [ref.component("core_engine").state("sync_manifest")]
    effects = ael.EffectSpec {
        has = ["io"]
        forbids = ["unsafe"]
    }
    pre = ["DesiredTarget paths are unique across the planned agent set."]
    post = [
        "Never mutates disk."
        "Unmanaged existing targets produce ConflictKind::UnmanagedExists unless approved via PlanOptions."
        "Drifted managed targets produce drift conflicts unless plan_force_drift=true."
        "Ops, conflicts, and warnings are deterministically sorted."
    ]
    errors = {
        UnsafePath = "Returned if duplicate desired target paths appear in the same plan."
    }
    satisfies = [ref.requirement("canonical_skill_and_prompt_sync")]
    preserves = [
        ref.invariant("never_clobber_unmanaged_targets")
        ref.invariant("deterministic_plan_and_render")
    ]
}

ext.DurableMutation(ref.component("core_engine"), "apply_sync") {
    interface = ref.interface("store_schema_v1")
    title = "Apply SyncPlan transactionally"
    statement = "Executes a conflict-free SyncPlan through the LockedApply -> VerifiedApply -> BackedUpApply -> AppliedOps typestate pipeline, capturing a pre-sync backup snapshot and committing manifest.toml atomically."
    lock_mode = "exclusive"
    backup_before_write = True
    atomic_write_mechanism = "Temp file/symlink/dir staged in target parent directory followed by rename + directory fsync"
    rollback_on_error = "On any op failure, restore_records_in_reverse restores all previously mutated targets from the pre-sync backup snapshot and leaves manifest.toml uncommitted."
    reads = [
        ref.component("core_engine").state("sync_manifest")
        ref.component("core_engine").state("apply_pipeline")
    ]
    writes = [
        ref.component("core_engine").state("sync_manifest")
        ref.component("core_engine").state("sync_backups")
        ref.component("core_engine").state("apply_pipeline")
    ]
    effects = ael.EffectSpec {
        has = ["io", "blocking"]
        forbids = ["unsafe"]
    }
    pre = ["SyncPlan contains zero unresolved SyncConflicts."]
    post = [
        "A pre-sync backup snapshot exists in sync_backups for every non-empty apply."
        "manifest.toml reflects every newly created, updated, or removed managed target."
        "Excess snapshots beyond max_sync_backups are pruned."
    ]
    errors = {
        SyncConflicts = "Returned immediately before acquiring mutations when plan.has_conflicts() is true."
        SyncPreconditionFailed = "Returned before any target mutation when on-disk state diverged from expected_before (TOCTOU guard)."
        SyncApplyFailed = "Returned if a target mutation fails after attempting reverse rollback of earlier ops."
    }
    satisfies = [ref.requirement("canonical_skill_and_prompt_sync")]
    preserves = [
        ref.invariant("never_clobber_unmanaged_targets")
        ref.invariant("atomic_pre_backed_up_sync")
    ]
}

ext.DurableMutation(ref.component("core_engine"), "rollback_sync") {
    interface = ref.interface("store_schema_v1")
    title = "Rollback targets and manifest from backup snapshot"
    statement = "Restores target files, symlinks, directories, and manifest.toml from a retained sync backup snapshot through the LockedRollback -> VerifiedRollback -> SafetyBackedUpRollback -> RestoredRollback typestate pipeline."
    lock_mode = "exclusive"
    backup_before_write = True
    atomic_write_mechanism = "Atomic parent-directory temp write/replace for files, symlinks, and directories plus atomic manifest.toml write"
    rollback_on_error = "Pre-rollback safety snapshot preserves pre-rollback state on disk unless caller explicitly disabled rollback_safety_backup."
    reads = [
        ref.component("core_engine").state("sync_manifest")
        ref.component("core_engine").state("sync_backups")
        ref.component("core_engine").state("rollback_pipeline")
    ]
    writes = [
        ref.component("core_engine").state("sync_manifest")
        ref.component("core_engine").state("sync_backups")
        ref.component("core_engine").state("rollback_pipeline")
    ]
    effects = ael.EffectSpec {
        has = ["io", "blocking"]
        forbids = ["unsafe"]
    }
    pre = ["Snapshot ID (if provided) contains no path separators or traversal segments."]
    post = [
        "When store root does not exist, returns NoSyncBackups or SyncBackupNotFound without creating directories or lock files."
        "Targets are restored in reverse order and manifest.toml is restored without clobbering unrelated entries from later syncs."
    ]
    errors = {
        NoSyncBackups = "Returned when no retained sync backup snapshots exist for the scope."
        SyncBackupNotFound = "Returned when snapshot_id does not exist or fails path-traversal validation."
        RollbackDrift = "Returned before mutation when targets drifted since the backup and rollback_force_drift=false."
    }
    satisfies = [ref.requirement("canonical_skill_and_prompt_sync")]
    preserves = [
        ref.invariant("rollback_drift_protection")
        ref.invariant("path_and_symlink_safety")
    ]
}

# --- Core Decisions ---

ael.Decision("deep_store_facade") {
    title = "Unify canonical store, manifest, apply, and rollback behind PatchbayStore"
    statement = "Expose canonical CRUD, snapshot loading, manifest reading, transactional sync apply, backup listing, and rollback through the PatchbayStore facade while keeping advisory locks and atomic filesystem helpers crate-private."
    rationale = "Centralizing all disk mutations behind PatchbayStore prevents callers in adapters, CLI, or app from bypassing advisory locks, pre-sync backups, or schema checks."
    motivated_by = [
        ref.invariant("atomic_pre_backed_up_sync")
        ref.invariant("manifest_schema_integrity")
    ]
    governs = [ref.component("core_engine")]
    rejected_alternatives = {
        scattered_low_level_fs_helpers = "Exporting raw lock, manifest, and backup helpers lets callers mutate files without holding store.lock or recording pre-sync snapshots."
    }
}

# --- Core Code & Verifier Bindings ---

impl.Bind(ref.interface("store_schema_v1")) {
    code = [
        impl.symbol("ConfigDoc", file = "crates/patchbay-core/src/store/schema.rs")
        impl.symbol("CatalogDoc", file = "crates/patchbay-core/src/store/schema.rs")
        impl.symbol("ManagedEntryWire", file = "crates/patchbay-core/src/sync/manifest.rs")
        impl.symbol("BackupTargetRecord", file = "crates/patchbay-core/src/sync/backup.rs")
    ]
}

impl.Bind(ref.component("core_engine").state("canonical_store")) {
    code = [impl.symbol("PatchbayStore")]
}

impl.Bind(ref.component("core_engine").state("sync_manifest")) {
    code = [impl.symbol("SyncManifest")]
}

impl.Bind(ref.component("core_engine").state("sync_backups")) {
    code = [impl.symbol("DEFAULT_MAX_SYNC_BACKUPS")]
}

impl.Bind(ref.component("core_engine").state("apply_pipeline")) {
    code = [
        impl.symbol("LockedApply")
        impl.symbol("VerifiedApply")
        impl.symbol("BackedUpApply")
        impl.symbol("AppliedOps")
    ]
}

impl.Bind(ref.component("core_engine").state("rollback_pipeline")) {
    code = [
        impl.symbol("LockedRollback")
        impl.symbol("VerifiedRollback")
        impl.symbol("SafetyBackedUpRollback")
        impl.symbol("RestoredRollback")
    ]
}

impl.Bind(ref.component("core_model").operation("resolve_paths")) {
    code = [
        impl.symbol("PathContext")
        impl.symbol("StoreLayout::scope_layout", file = "crates/patchbay-core/src/paths.rs")
    ]
    verified_by = [impl.symbol("path_context_and_project_normalization")]
}

impl.Bind(ref.component("core_model").operation("validate_slug")) {
    code = [
        impl.symbol("Slug::new", file = "crates/patchbay-core/src/slug.rs")
        impl.symbol("normalize_slug")
    ]
    verified_by = [impl.symbol("slug_validation_accepts_and_rejects_expected_values")]
}

impl.Bind(ref.component("core_model").operation("parse_markdown")) {
    code = [
        impl.symbol("parse_skill_md")
        impl.symbol("parse_prompt_md")
        impl.symbol("render_prompt_with_passthrough_frontmatter")
    ]
    verified_by = [
        impl.symbol("frontmatter_edge_cases_and_skill_parsing")
        impl.symbol("prompt_parsing_title_precedence_and_extras")
    ]
}

impl.Bind(ref.component("core_engine").operation("load_snapshot")) {
    code = [
        impl.symbol("PatchbayStore::snapshot", file = "crates/patchbay-core/src/store/snapshot.rs")
        impl.symbol("PatchbayStore::load_manifest", file = "crates/patchbay-core/src/store/mod.rs")
    ]
    verified_by = [
        impl.symbol("pre_init_reads_create_nothing_and_init_is_idempotent")
        impl.symbol("snapshot_surfaces_non_fatal_diagnostics_alongside_healthy_resources")
    ]
}

impl.Bind(ref.component("core_engine").operation("mutate_store")) {
    code = [
        impl.symbol("PatchbayStore::create_skill_from_dir", file = "crates/patchbay-core/src/store/skills.rs")
        impl.symbol("PatchbayStore::save_prompt", file = "crates/patchbay-core/src/store/prompts.rs")
        impl.symbol("atomic_write_bytes")
        impl.symbol("copy_tree_safe")
    ]
    verified_by = [
        impl.symbol("concurrent_mutations_and_snapshots_under_advisory_lock")
        impl.symbol("skill_crud_supporting_files_replace_and_verbatim_preservation")
        impl.symbol("prompt_crud_ordering_ties_reorder_and_overflow")
    ]
}

impl.Bind(ref.component("core_engine").operation("plan_sync")) {
    code = [impl.symbol("plan_sync")]
    verified_by = [
        impl.symbol("unified_diff_preview_covers_create_update_and_remove")
        impl.symbol("managed_drift_blocks_unless_allow_drift_is_enabled")
    ]
}

impl.Bind(ref.component("core_engine").operation("apply_sync")) {
    code = [
        impl.symbol("PatchbayStore::apply_sync_plan", file = "crates/patchbay-core/src/store/mod.rs")
        impl.symbol("BackedUpApply::execute_ops", file = "crates/patchbay-core/src/sync/apply.rs")
    ]
    verified_by = [
        impl.symbol("toctou_precondition_blocks_when_disk_changes_after_planning")
        impl.symbol("mid_apply_failure_automatically_rolls_back_earlier_ops")
        impl.symbol("backup_retention_prunes_oldest_snapshots")
    ]
}

impl.Bind(ref.component("core_engine").operation("rollback_sync")) {
    code = [
        impl.symbol("PatchbayStore::rollback_sync", file = "crates/patchbay-core/src/store/mod.rs")
        impl.symbol("SafetyBackedUpRollback::restore_targets", file = "crates/patchbay-core/src/sync/rollback.rs")
    ]
    verified_by = [
        impl.symbol("rollback_blocks_on_post_sync_drift_unless_forced_and_creates_safety_snapshot")
        impl.symbol("rollback_of_older_snapshot_preserves_manifest_entries_from_later_syncs")
        impl.symbol("rollback_latest_when_no_backups_returns_no_sync_backups")
    ]
}

impl.Bind(ref.invariant("manifest_schema_integrity")) {
    verified_by = [
        impl.symbol("corrupt_manifest_with_mismatched_entry_kind_and_payload_is_rejected")
        impl.symbol("settings_and_catalog_toml_are_deterministic_and_corrupt_files_are_never_overwritten")
    ]
}

impl.Bind(ref.invariant("atomic_pre_backed_up_sync")) {
    verified_by = [
        impl.symbol("toctou_precondition_blocks_when_disk_changes_after_planning")
        impl.symbol("mid_apply_failure_automatically_rolls_back_earlier_ops")
    ]
}

impl.Bind(ref.invariant("rollback_drift_protection")) {
    verified_by = [
        impl.symbol("rollback_blocks_on_post_sync_drift_unless_forced_and_creates_safety_snapshot")
    ]
}
