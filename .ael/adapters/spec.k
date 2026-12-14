import ael
import ael.impl
import ael.ref

# =============================================================================
# Adapters Subsystem (R3: Agent target boundaries, non-destructive import, limits)
# =============================================================================

ael.Interface("agent_adapter_contract") {
    mechanism = "api"
    compatibility = "Send + Sync Rust trait registered in builtin_adapters(); adding an agent requires an AgentId variant in core_model and per-agent UI arrays in app_ui."
    title = "AgentAdapter Trait Contract"
    statement = "Polymorphic per-agent boundary encapsulating config_root, skills_dir, PromptTarget, prompt discovery, and scans_shared_skills_pool()."
    preserves = [
        ref.invariant("structured_agent_limit_warnings")
        ref.invariant("never_clobber_unmanaged_targets")
    ]
}

ael.Measure("antigravity_prompt_bytes") {
    scope = [ref.component("adapters")]
    unit = "bytes"
    title = "Antigravity rendered GEMINI.md size"
    statement = "Rendered byte length of Antigravity's single-file global system prompt (~/.gemini/config/GEMINI.md), warned when exceeding 24,000 bytes (ANTIGRAVITY_MAX_PROMPT_BYTES)."
}

ael.Invariant("structured_agent_limit_warnings") {
    category = "consistency"
    title = "Surface agent limits as structured warnings without silent truncation"
    statement = "Agent-specific constraints—Antigravity's 24,000-byte per-file rule cap, OpenCode's implicit ~/.agents/skills/ shared pool shadow, uninstalled agent roots, and symlinked ancestors—must emit structured diagnostics or SyncWarnings without silently truncating content or creating missing agent config roots."
    scope = [ref.component("adapters")]
    bounds = [
        ael.Bound {
            measure = ref.measure("antigravity_prompt_bytes")
            op = "<="
            limit = 24000
            workload = "Warning threshold before SyncWarningKind::SizeLimitExceeded is emitted (content is never truncated)."
        }
    ]
}

ael.Invariant("non_destructive_import_contract") {
    category = "safety"
    title = "Non-destructive import with all-or-nothing Fail policy"
    statement = "Discovery and import must never modify or delete source files or symlinks in any agent directory or ~/.agents/skills/; batch import skips diverged duplicates and unmanaged external symlinks by default, and ImportConflictPolicy::Fail prechecks all candidates before writing anything."
    scope = [ref.component("adapters")]
}

# --- Adapter Operations ---

ael.Operation(ref.component("adapters"), "discover_workspace") {
    interface = ref.interface("agent_adapter_contract")
    title = "Discover agents and inspect workspace (read-only)"
    statement = "Scans all built-in agents and ~/.agents/skills/, integrates implicit shared-pool visibility for OpenCode, classifies Managed vs. Unmanaged entries against manifest.toml, and groups duplicates/divergences."
    calls = [
        ref.component("core_engine").operation("load_snapshot")
        ref.component("core_engine").operation("plan_sync")
    ]
    effects = ael.EffectSpec {
        has = ["io"]
        forbids = ["unsafe"]
    }
    post = [
        "Never mutates agent directories, ~/.agents/skills/, or the canonical store."
        "Missing agent config directories produce an empty uninstalled report without errors."
        "Broken, cyclic, or nested symlinks are reported as diagnostics rather than panicking."
    ]
    satisfies = [ref.requirement("non_destructive_discovery_and_import")]
    preserves = [
        ref.invariant("structured_agent_limit_warnings")
        ref.invariant("non_destructive_import_contract")
    ]
}

ael.Operation(ref.component("adapters"), "import_discovered") {
    title = "Import discovered skills and prompts into canonical store"
    statement = "Copies eligible discovered skills and global prompts into PatchbayStore while preserving all original agent files and symlinks untouched."
    calls = [ref.component("core_engine").operation("mutate_store")]
    effects = ael.EffectSpec {
        has = ["io", "blocking"]
        forbids = ["unsafe"]
    }
    pre = ["DiscoveryReport was produced for the target PathContext."]
    post = [
        "Original files and symlinks in agent directories and ~/.agents/skills/ remain byte-for-byte unchanged."
        "Under ImportConflictPolicy::Fail, if any candidate conflicts, zero items are written to the canonical store."
    ]
    errors = {
        AlreadyExists = "Returned under ImportConflictPolicy::Fail when a target slug already exists in store."
        NotFound = "Returned when targeted skill slug is absent from the DiscoveryReport."
        NotImportable = "Returned when the selected candidate has blocking diagnostics (e.g. broken or nested symlinks)."
    }
    satisfies = [ref.requirement("non_destructive_discovery_and_import")]
    preserves = [ref.invariant("non_destructive_import_contract")]
}

ael.Operation(ref.component("adapters"), "plan_store_sync") {
    interface = ref.interface("agent_adapter_contract")
    title = "Render agent targets and compute store SyncPlan"
    statement = "Renders canonical enabled skills and prompts into agent-specific DesiredTargets (single-file GEMINI.md/AGENTS.md or patchbay-<slug>.md Kiro steering files), skips uninstalled agents with warnings, and delegates diffing/conflict detection to core_engine::plan_sync."
    calls = [
        ref.component("core_engine").operation("load_snapshot")
        ref.component("core_engine").operation("plan_sync")
    ]
    effects = ael.EffectSpec {
        has = ["io"]
        forbids = ["unsafe"]
    }
    post = [
        "Never emits targets for agents whose config_root does not exist on disk."
        "Never truncates prompts exceeding ANTIGRAVITY_MAX_PROMPT_BYTES; records SyncWarningKind::SizeLimitExceeded instead."
        "Kiro steering files are prefixed with patchbay- so unmanaged steering files stay untouched."
    ]
    satisfies = [ref.requirement("canonical_skill_and_prompt_sync")]
    preserves = [
        ref.invariant("structured_agent_limit_warnings")
        ref.invariant("never_clobber_unmanaged_targets")
        ref.invariant("deterministic_plan_and_render")
    ]
}

# --- Adapter Decisions ---

ael.Decision("agent_adapter_encapsulation") {
    title = "Encapsulate per-agent rules behind AgentAdapter"
    statement = "Encapsulate per-agent config roots, skills directories, PromptTarget layouts, and shared-pool scanning behind AgentAdapter implementations registered in builtin_adapters()."
    rationale = "Keeping agent-specific path and discovery behavior on the trait keeps discovery, import, and rendering uniform across Antigravity, OpenCode, and Kiro."
    motivated_by = [ref.invariant("structured_agent_limit_warnings")]
    governs = [
        ref.component("adapters")
        ref.interface("agent_adapter_contract")
    ]
    rejected_alternatives = {
        matching_agent_id_variants = "Scattering match AgentId branches across discovery and render logic couples every workflow to each agent's quirks and makes adding agents error-prone."
    }
}

ael.Decision("kiro_prefixed_managed_steering") {
    title = "Prefix PatchBay-managed Kiro steering files with patchbay-"
    statement = "Render PatchBay-managed Kiro prompt modules as ~/.kiro/steering/patchbay-<slug>.md rather than overwriting unprefixed steering files."
    rationale = "Kiro's steering directory holds arbitrary user-authored Markdown files and symlinks that PatchBay must coexist with without clobbering."
    motivated_by = [ref.invariant("never_clobber_unmanaged_targets")]
    governs = [ref.component("adapters").operation("plan_store_sync")]
    rejected_alternatives = {
        unprefixed_steering_filenames = "Writing raw <slug>.md filenames into ~/.kiro/steering/ collides with unmanaged user steering files and symlinks."
    }
}

# --- Adapter Bindings ---

impl.Bind(ref.interface("agent_adapter_contract")) {
    code = [
        impl.symbol("AgentAdapter")
        impl.symbol("builtin_adapters")
    ]
    verified_by = [impl.symbol("adapters_resolve_expected_paths_under_fake_home")]
}

impl.Bind(ref.measure("antigravity_prompt_bytes")) {
    verified_by = [
        impl.symbol("antigravity_24kb_cap_and_opencode_shared_shadow_emit_warnings_without_truncating")
        impl.symbol("antigravity_prompts_and_24kb_limit_warning")
    ]
}

impl.Bind(ref.invariant("structured_agent_limit_warnings")) {
    verified_by = [
        impl.symbol("antigravity_24kb_cap_and_opencode_shared_shadow_emit_warnings_without_truncating")
        impl.symbol("opencode_shared_pool_shadow_and_collision_detection")
        impl.symbol("uninstalled_agents_are_skipped_with_warning_and_never_created")
    ]
}

impl.Bind(ref.invariant("non_destructive_import_contract")) {
    verified_by = [
        impl.symbol("real_world_symlink_topology_opencode_implicit_pool_and_non_destructive_import")
        impl.symbol("broken_link_in_one_agent_does_not_enable_it_and_fail_policy_is_all_or_nothing")
        impl.symbol("include_external_symlinks_imports_without_mutating_source_or_target")
    ]
}

impl.Bind(ref.component("adapters").operation("discover_workspace")) {
    code = [
        impl.symbol("discover_all_for_store")
        impl.symbol("inspect_workspace")
    ]
    verified_by = [
        impl.symbol("symlink_torture_broken_chained_cyclic_and_nested_symlinks")
        impl.symbol("inspect_workspace_and_targeted_skill_imports_work_consistently")
    ]
}

impl.Bind(ref.component("adapters").operation("import_discovered")) {
    code = [
        impl.symbol("import_discovered")
        impl.symbol("import_skill_groups")
        impl.symbol("import_skill_candidate")
    ]
    verified_by = [
        impl.symbol("diverged_conflicts_skip_on_batch_and_resolve_via_explicit_slug_override")
        impl.symbol("broken_link_in_one_agent_does_not_enable_it_and_fail_policy_is_all_or_nothing")
    ]
}

impl.Bind(ref.component("adapters").operation("plan_store_sync")) {
    code = [
        impl.symbol("plan_sync_for_store")
        impl.symbol("MANAGED_PROMPT_FILE_PREFIX")
    ]
    verified_by = [
        impl.symbol("end_to_end_sync_and_rollback_across_all_three_agents_preserves_unmanaged_symlinks")
        impl.symbol("disabling_copy_strategy_skill_removes_copied_dir_and_warns_on_symlinked_parent")
    ]
}
