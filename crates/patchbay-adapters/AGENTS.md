# patchbay-adapters — Agent Guide

## Role

Implements the `AgentAdapter` trait and all agent-specific path resolution, discovery, and target rendering rules for Antigravity, OpenCode, and Kiro.

## Rules

- **Strict path injection:** Every adapter method must derive paths from `&PathContext` (never call `std::env::var("HOME")` or `dirs` directly).
- **Preserve unmanaged files and symlinks:** Never overwrite, unlink, or delete files/symlinks in an agent directory that are not tracked in PatchBay's manifest (for example, external symlinks in `~/.kiro/steering/`).
- **Respect agent constraints:** Surface agent-specific limits (such as Antigravity's 24 KB per-file rule cap or OpenCode's `~/.agents/skills/` shared scan) as structured warnings/metadata rather than silently truncating or duplicating.
- **Keep agent-specific rules on `AgentAdapter`:** Encapsulate per-agent paths, prompt targets, and behaviors (such as `scans_shared_skills_pool()`) on `AgentAdapter` implementations registered in `builtin_adapters()`, rather than matching `AgentId` variants across discovery/render logic. (Adding a new agent still requires adding its `AgentId` variant in `patchbay-core` and updating fixed per-agent UI arrays in `patchbay-app`.)
- **Fixture-backed tests:** Test each adapter against temp directories and anonymized fixtures covering symlinks, unmanaged files, and missing directories.

## Module Map

- `src/lib.rs` — thin crate root with curated flat re-exports (`patchbay_adapters::*`).
- `src/adapters.rs` — `AgentAdapter` trait, `PromptTarget`, `ANTIGRAVITY_MAX_PROMPT_BYTES`, `AntigravityAdapter`, `OpenCodeAdapter`, `KiroAdapter`, and `builtin_adapters()`.
- `src/fs_inspect.rs` — symlink-safe path inspection, bounded chain resolution, `ManagedTargetSet`, and `Ownership` / `EntryLinkKind` classification.
- `src/discovery/` — read-only cross-agent discovery:
  - `mod.rs` — `discover_all`, `discover_all_for_store`, `discover_all_with_managed`, and shared-pool integration.
  - `types.rs` — `DiscoveryReport`, `AgentDiscovery`, `DiscoveredSkill`, `DiscoveredPrompt`, `SkillGroup`, `PromptGroup`, diagnostics.
  - `scan.rs` — directory/file scanning for skills and prompts.
  - `grouping.rs` — cross-agent slug deduplication and divergence classification.
- `src/import/` — non-destructive import into `PatchbayStore`:
  - `types.rs` — `ImportOptions`, `ImportConflictPolicy`, `ImportError`, `ImportReport`, skip reasons.
  - `single.rs` — `import_skill`, `import_prompt`, and candidate/enablement helpers.
  - `batch.rs` — `import_discovered` with all-or-nothing `Fail` pre-check.
- `src/render.rs` — target rendering (`render_adapter_targets`, `render_all_targets`, `render_single_file_prompts`) and `plan_sync_for_store`.
- `tests/discovery_import_tests.rs`, `tests/render_sync_tests.rs` — fixture-backed integration tests.
