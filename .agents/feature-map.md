# PatchBay — Codebase Feature Map

A failure-first navigation map linking every user-facing feature, UI screen, CLI command, and runtime invariant to the exact files and symbols that own it.

> **Testing & interacting with the app?** See [.agents/skills/patchbay-app-testing/SKILL.md](skills/patchbay-app-testing/SKILL.md).
> **Changed code or added a feature?** Keep this map and the testing skill in sync using [.agents/skills/patchbay-feature-map-sync/SKILL.md](skills/patchbay-feature-map-sync/SKILL.md) (check with `.agents/skills/patchbay-feature-map-sync/scripts/check_drift.py`).

---

## System Architecture & Data Flow

```mermaid
flowchart LR
    UI["patchbay-app / ui/*\nPure Rune Views"] -->|mutates| State["patchbay-app / state/*\nUI State Machines"]
    State -->|Command via mpsc| Worker["patchbay-app / worker/*\nBackground Thread (Engine)"]
    Worker -->|calls| Adapters["patchbay-adapters\nDiscovery, Import, Render"]
    Worker -->|calls| Core["patchbay-core\nStore, Sync, Diff, Backups"]
    Adapters -->|calls| Core
    Core -->|atomic I/O| Disk[("~/.config/patchbay\n& Agent Config Dirs")]
    Worker -->|Arc&lt;AppSnapshot&gt; + Waker| State
    State -->|renders| UI
    CLI["patchbay-cli\nThin CLI Shell"] -->|calls| Adapters
    CLI -->|calls| Core
```

**Crate boundary rule:** `patchbay-core` has zero adapter/UI deps; `patchbay-adapters` has zero UI deps; `patchbay-app` and `patchbay-cli` stay thin shells over core + adapters.

---

## Quick Triage: Symptom → Where to Go

| When you see this failure / bug… | Start here |
|---|---|
| Top bar clips macOS traffic-light buttons or drag region breaks | `crates/patchbay-app/src/main.rs` (`Titlebar::new`), `crates/patchbay-app/src/ui/mod.rs` (`TOP_BAR_HEIGHT`, `top_bar`, `cx.chrome_insets()`) |
| A button click does nothing or Rune script says `no element with key` | Check key spelling in `crates/patchbay-app/src/ui/*`, check `/` wasn't embedded in key (`snapshot/review.rs::row_key`), verify handler in `crates/patchbay-app/src/state/*` |
| App hangs on startup or stays stuck on `"Scanning…"` | `crates/patchbay-app/src/main.rs` (`init`), `crates/patchbay-app/src/state/mod.rs` (`setup`, `poll`, `drain_worker`), `crates/patchbay-app/src/worker/mod.rs` (`Worker::spawn`, `set_waker`) |
| Worker error / panic or `"Worker stopped"` banner | `crates/patchbay-app/src/worker/mod.rs` (`catch_unwind`), `crates/patchbay-app/src/worker/engine.rs` (`Engine::run`), `crates/patchbay-app/src/state/mod.rs` (`handle_worker_disconnected`) |
| Skill or prompt toggle flickers, reverts, or shows wrong dirty pip | `crates/patchbay-app/src/state/mod.rs` (`ToggleTracker`, `ToggleDisplayState`), `crates/patchbay-app/src/snapshot/build.rs` (dirty flags) |
| Search, agent filter, or status filter hides/shows wrong skill cards | `crates/patchbay-app/src/state/skills.rs`, `crates/patchbay-app/src/ui/skills.rs` |
| Unmanaged skill can't be imported, or diverged copies don't show picker | `crates/patchbay-adapters/src/discovery/grouping.rs`, `crates/patchbay-adapters/src/import/single.rs` (`is_skill_entry_eligible`, `pick_preferred_skill_entry`), `crates/patchbay-app/src/snapshot/build.rs` |
| Prompt editor won't save, loses draft, or delete confirmation misfires | `crates/patchbay-app/src/state/prompts.rs` (`PromptEditor`, `PromptEditorState`, `DeleteConfirmation`), `crates/patchbay-app/src/ui/prompts/editor.rs` |
| Live prompt preview disagrees with synced file or 24 KB warning is wrong | `crates/patchbay-app/src/snapshot/preview.rs`, `crates/patchbay-adapters/src/render.rs`, `crates/patchbay-adapters/src/adapters.rs` (`ANTIGRAVITY_MAX_PROMPT_BYTES`) |
| Kiro unmanaged steering file overwritten or missing from preview | `crates/patchbay-adapters/src/adapters.rs` (`KiroAdapter`), `crates/patchbay-adapters/src/render.rs`, `crates/patchbay-core/src/sync/planner.rs`, `crates/patchbay-app/src/snapshot/build.rs` |
| Diff viewer shows wrong hunks, line numbers, or symlink target | `crates/patchbay-core/src/sync/diff.rs` (`compute_file_diff`, `compute_dir_diff`), `crates/patchbay-app/src/snapshot/review.rs`, `crates/patchbay-app/src/ui/review/diff.rs` |
| Apply Sync fails with `"Plan changed; review again"` or TOCTOU conflict | `crates/patchbay-app/src/worker/engine.rs` (`plan_id`, `last_plan`), `crates/patchbay-core/src/sync/apply.rs` |
| Unmanaged target conflict won't adopt (`Replace unmanaged`) | `crates/patchbay-app/src/state/review.rs`, `crates/patchbay-app/src/worker/engine.rs` (`ApproveUnmanaged`, `approved` set), `crates/patchbay-core/src/sync/planner.rs` (`PlanOptions`) |
| Rollback fails, missing backup card, or confirmation gets stuck | `crates/patchbay-core/src/sync/rollback.rs`, `crates/patchbay-core/src/sync/backup.rs`, `crates/patchbay-app/src/state/review.rs` (`RollbackConfirmState`), `crates/patchbay-app/src/ui/review/backups.rs` |
| Store fails to load (`config.toml` / `catalog.toml` / `SKILL.md` / prompt frontmatter) | `crates/patchbay-core/src/store/schema.rs`, `crates/patchbay-core/src/toml_util.rs`, `crates/patchbay-core/src/frontmatter.rs`, `crates/patchbay-core/src/skill.rs`, `crates/patchbay-core/src/prompt.rs` |
| Wrong agent path detected or symlink loop/escape during scan | `crates/patchbay-adapters/src/adapters.rs`, `crates/patchbay-adapters/src/fs_inspect.rs`, `crates/patchbay-adapters/src/discovery/scan.rs` |
| CLI flag parsing, exit code, or output formatting bug | `crates/patchbay-cli/src/cli.rs`, `crates/patchbay-cli/src/commands.rs`, `crates/patchbay-cli/src/format/*` |
| `patchbay-lint` or Clippy fails on a struct you added | `crates/patchbay-lint/src/lib.rs` (6 explicit state-machine rules), root `Cargo.toml` (`[workspace.lints.clippy]`) |

---

## Feature-by-Feature Map

### 1. App Shell, Window Chrome, Navigation & Scenes

Owns the window configuration, macOS titlebar inset, sidebar navigation, detected-agent status rows, status bar, notices, and named Rune debug/screenshot scenes.

| Layer | Files | Key Symbols / Responsibilities |
|---|---|---|
| Entrypoint & Scenes | `crates/patchbay-app/src/main.rs` | `init()`, `AppSpec`, `Titlebar::new(ui::TOP_BAR_HEIGHT)`, registered scenes (`skills`, `prompts`, `prompts-preview`, `prompts-kiro`, `review`, `review-backups`) |
| Shell UI | `crates/patchbay-app/src/ui/mod.rs` | `view()`, `TOP_BAR_HEIGHT`, `top_bar()` (uses `cx.chrome_insets()`), `sidebar()` (`nav-skills`, `nav-prompts`, `nav-review`, `detected-agents`), `status_bar()` (`notice`, `store-path`), `view_header()` (`goto-review`) |
| Shared Widgets | `crates/patchbay-app/src/ui/widgets.rs` | `Palette`, `Tone`, `ButtonKind`, `pill`, `badge`, `button`, `agent_toggle`, `agent_pill`, `segment_tab`, `scrollable_code_block`, `dot` |
| Navigation State | `crates/patchbay-app/src/state/mod.rs` | `View`, `State::set_view()` (cancels armed confirmations on view switch), `WorkerStatus`, `WorkerConnection`, `Notice` |
| Tests | `crates/patchbay-app/src/tests/skills_ui_tests.rs` | Titlebar chrome inset clearance test, sidebar navigation, detected-agents status |

---

### 2. Skills Management View & Import Flow

Owns skill browsing, search, per-agent & status filtering, optimistic per-agent enablement toggles, expandable skill details, unmanaged skill discovery, one-click / batch / diverged-candidate import, and diagnostic cards.

| Layer | Files | Key Symbols / Responsibilities |
|---|---|---|
| View | `crates/patchbay-app/src/ui/skills.rs` | `skills_view()`, search input (`skills-search`), agent filter pills (`filter-agent-*`), status filter tabs (`filter-status-*`), canonical cards (`skill-*`, `skill-toggle-*`), unmanaged cards (`unmanaged-*`, `import-*`, `choose-copy-*`, `import-candidate-*`, `import-all`) |
| State | `crates/patchbay-app/src/state/skills.rs` | `SkillExpansion` (collapsed / canonical / unmanaged / importing), filtering helpers, candidate picker state |
| Optimistic Toggles | `crates/patchbay-app/src/state/mod.rs` | `ToggleTracker`, `ToggleDisplayState`, `State::toggle_skill()` |
| Snapshot Projection | `crates/patchbay-app/src/snapshot/mod.rs`, `crates/patchbay-app/src/snapshot/build.rs` | `SkillCard`, `UnmanagedCard`, `UnmanagedResolution`, `TargetState` |
| Worker Execution | `crates/patchbay-app/src/worker/engine.rs` | Handles `SetSkillEnabled`, `ImportSkill`, `ImportCandidate`, `ImportAllSafe` |
| Adapter Import Rules | `crates/patchbay-adapters/src/import/single.rs`, `crates/patchbay-adapters/src/import/batch.rs`, `crates/patchbay-adapters/src/import/types.rs` | `import_skill()`, `import_discovered()`, `is_skill_entry_eligible()`, `pick_preferred_skill_entry()`, `enable_agents_for_skill_entry()` |
| Core Skill Model & Store | `crates/patchbay-core/src/skill.rs`, `crates/patchbay-core/src/store/skills.rs` | `Skill`, `SkillFrontmatter`, `parse_skill_md()`, `create_skill`, `create_skill_from_dir`, `set_skill_enabled` |
| Tests | `crates/patchbay-app/src/tests/skills_ui_tests.rs`, `crates/patchbay-adapters/tests/discovery_import_tests.rs` | Search/filter tests, optimistic toggle, one-click import, diverged copy import |

---

### 3. Global System Prompts Workbench & Live Per-Agent Preview

Owns composable prompt modules, deterministic ordering, per-agent toggles, Markdown editor (create / edit / revert / two-step delete), and live per-agent rendered previews (Antigravity `GEMINI.md` with 24 KB budget meter, OpenCode `AGENTS.md`, Kiro `steering/patchbay-*.md` + preserved unmanaged files).

| Layer | Files | Key Symbols / Responsibilities |
|---|---|---|
| Workbench Shell | `crates/patchbay-app/src/ui/prompts/mod.rs` | Module stack (`prompt-list`), `+ New` (`prompt-new`), reorder arrows (`prompt-up-*`, `prompt-down-*`), toggles (`prompt-toggle-*`), Editor/Preview tabs (`prompt-tab-editor`, `prompt-tab-preview`), `gemini-budget-pill` |
| Editor Pane | `crates/patchbay-app/src/ui/prompts/editor.rs` | `prompt-slug-input`, `prompt-body-input`, `prompt-save`, `prompt-revert`, `prompt-delete` (two-step confirm) |
| Preview Pane | `crates/patchbay-app/src/ui/prompts/preview.rs` | Agent tabs (`preview-agent-*`), Antigravity 24 KB meter (`gemini-budget`, `gemini-over-cap`), OpenCode rendered output, Kiro managed file list (`preview-kiro-file-*`) & unmanaged files (`preview-kiro-unmanaged-*`) |
| Editor State Machine | `crates/patchbay-app/src/state/prompts.rs` | `PromptEditor`, `PromptEditorState` (`Empty` / `Editing` / `Creating` / `Saving`), `DeleteConfirmation` (`Idle` / `Armed`), dirty tracking, reorder helpers |
| Live Draft Preview | `crates/patchbay-app/src/snapshot/preview.rs` | Renders live unsaved drafts on the UI thread using `patchbay-adapters::render` rules without disk I/O |
| Worker Execution | `crates/patchbay-app/src/worker/engine.rs` | Handles `SavePrompt`, `DeletePrompt`, `ReorderPrompts`, `SetPromptEnabled` |
| Adapter Rendering | `crates/patchbay-adapters/src/render.rs`, `crates/patchbay-adapters/src/adapters.rs` | `render_single_file_prompts()`, `render_adapter_targets()`, `ANTIGRAVITY_MAX_PROMPT_BYTES` (`24_000`) |
| Core Prompt Model & Store | `crates/patchbay-core/src/prompt.rs`, `crates/patchbay-core/src/store/prompts.rs` | `PromptModule`, `PromptFrontmatter`, `parse_prompt_md()`, `save_prompt`, `delete_prompt`, `reorder_prompts`, `set_prompt_enabled` |
| Tests | `crates/patchbay-app/src/tests/prompts_ui_tests.rs`, `crates/patchbay-adapters/tests/render_sync_tests.rs` | Editor CRUD/revert/delete, reorder, live per-agent preview, 24 KB cap warnings, Kiro unmanaged preservation |

---

### 4. Review, Diffs, Apply Sync & Rollback Workbench

Owns pending change inspection, agent filtering, unified file/directory/symlink diffs, unmanaged target conflict adoption, stale-plan validation, atomic apply, and retained backup snapshot restoration.

| Layer | Files | Key Symbols / Responsibilities |
|---|---|---|
| Header & Tabs | `crates/patchbay-app/src/ui/review/mod.rs` | `review-rescan`, `apply-sync`, `rollback-last` (`rollback-last-confirm`, `rollback-last-cancel`), `review-tab-changes`, `review-tab-backups`, `review-filter-*` |
| Changes Master List | `crates/patchbay-app/src/ui/review/changes.rs` | `review-in-sync`, `op-list`, `agent-group-*`, `op-*`, `conflict-*`, `review-warnings` |
| Diff Inspector | `crates/patchbay-app/src/ui/review/diff.rs` | `review-diff-pane`, `op-inspector-*`, `conflict-inspector-*`, `adopt-*` (`Replace unmanaged`), unified hunk/add/del/symlink/dir rendering |
| Backups & Restore | `crates/patchbay-app/src/ui/review/backups.rs` | `backup-list`, `backup-card-*`, `backup-restore-*` -> `backup-confirm-*` / `backup-cancel-*` |
| Review State | `crates/patchbay-app/src/state/review.rs`, `crates/patchbay-app/src/state/mod.rs` | `ReviewPane`, `ReviewSelection`, `SelectionState<ReviewSelection>`, `RollbackConfirmState` (surface-scoped: header vs specific backup card) |
| Review Snapshot Builder | `crates/patchbay-app/src/snapshot/review.rs` | Builds `ReviewModel`, `OpRow`, `ConflictRow`, `DiffPayload`, `BackupCard`, and sanitizes keys via `row_key()` (replaces `/` with `_`) |
| Worker Execution | `crates/patchbay-app/src/worker/engine.rs` | `plan_id` & `last_plan` stale-plan check (`"Plan changed; review again"`), `approved` unmanaged paths (cleared on `Rescan`), `ApplySync`, `RollbackLast`, `RollbackSnapshot` |
| Core Sync Engine | `crates/patchbay-core/src/sync/` | `planner.rs` (`plan_sync`), `diff.rs` (`compute_file_diff`, `compute_dir_diff`), `apply.rs` (`apply_sync` + TOCTOU checks), `rollback.rs` (`rollback_sync`), `backup.rs` (`list_sync_backups`, capture & pruning), `manifest.rs` (`SyncManifest`), `observe.rs` (`hash_dir_tree`), `fs_ops.rs` |
| Tests | `crates/patchbay-app/src/tests/review_ui_tests.rs`, `crates/patchbay-app/src/tests/worker_tests.rs`, `crates/patchbay-core/tests/sync_tests.rs` | Diff rendering, conflict adoption, stale-plan rejection, two-step rollback confirmation, atomic apply/rollback |

---

### 5. Background Worker & Snapshot Architecture

Keeps Rune's single-threaded UI loop completely non-blocking.

| File | Key Symbols / Responsibilities |
|---|---|
| `crates/patchbay-app/src/worker/mod.rs` | `Command`, `Activity`, `Notice`, `WorkerEvent`, `Worker::spawn()` (`rune::task::serve`), panic catching (`catch_unwind`), `set_waker()` |
| `crates/patchbay-app/src/worker/engine.rs` | `Engine` (zero Rune imports): runs `PatchbayStore` + `patchbay-adapters`, maintains `plan_id`, `last_plan`, `approved`, builds `Arc<AppSnapshot>` |
| `crates/patchbay-app/src/snapshot/mod.rs` | Pure immutable UI types (`AppSnapshot`, `SnapshotPhase`, `AgentStatus`, `SkillCard`, `PromptCard`, `ReviewModel`, `BackupCard`) |
| `crates/patchbay-app/src/snapshot/build.rs` | Worker-only projection from `StoreSnapshot` + `DiscoveryReport` + `SyncPlan` + `Vec<SyncBackupSummary>` into `AppSnapshot` |
| `crates/patchbay-app/src/tests/worker_tests.rs` | Worker lifecycle, panic/disconnect recovery, stale-plan rejection, end-to-end worker commands |

---

### 6. Agent Discovery, Path Resolution & Symlink Safety

| File | Key Symbols / Responsibilities |
|---|---|
| `crates/patchbay-adapters/src/adapters.rs` | `AgentAdapter` trait, `PromptTarget`, `AntigravityAdapter` (`~/.gemini/config`), `OpenCodeAdapter` (`~/.config/opencode`, `scans_shared_skills_pool() = true`), `KiroAdapter` (`~/.kiro`), `builtin_adapters()` |
| `crates/patchbay-adapters/src/fs_inspect.rs` | Bounded symlink chain resolution, loop detection, `ManagedTargetSet`, `Ownership` (`Managed`/`Unmanaged`), `EntryLinkKind` |
| `crates/patchbay-adapters/src/discovery/mod.rs` | `discover_all()`, `discover_all_for_store()`, `discover_all_with_managed()`, `~/.agents/skills/` shared-pool scanning |
| `crates/patchbay-adapters/src/discovery/scan.rs` | Directory & file scanning for skills (`SKILL.md`) and prompts |
| `crates/patchbay-adapters/src/discovery/grouping.rs` | Cross-agent slug deduplication & `GroupRelation` (`Single`, `Identical`, `Diverged`) |
| `crates/patchbay-adapters/src/discovery/types.rs` | `DiscoveryReport`, `AgentDiscovery`, `DiscoveredSkill`, `DiscoveredPrompt`, `SkillGroup`, `PromptGroup` |

---

### 7. Canonical Store, Domain Model & Parsers (`patchbay-core`)

| File | Key Symbols / Responsibilities |
|---|---|
| `crates/patchbay-core/src/model.rs` | `AgentId`, `ResourceKind`, `Scope`, `SyncStrategy`, `OnConflict`, `AgentSettings`, `StoreSettings`, `StoreSnapshot` |
| `crates/patchbay-core/src/paths.rs` | `PathContext`, `StoreLayout`, `ScopeLayout` (all paths derived here; never read `$HOME` in library code) |
| `crates/patchbay-core/src/slug.rs` | `Slug` validation & `normalize_slug()` |
| `crates/patchbay-core/src/frontmatter.rs` | `split_frontmatter()`, `parse_yaml_mapping()` |
| `crates/patchbay-core/src/toml_util.rs` | Shared `SCHEMA_VERSION` (`1`) versioned TOML load/save |
| `crates/patchbay-core/src/store/mod.rs` | `PatchbayStore` (`init`, `is_initialized`, settings, sync delegators) |
| `crates/patchbay-core/src/store/schema.rs` | `config.toml`, `catalog.toml`, `scope.toml` serde schemas (note: `[prompts.<slug>]` requires `order: u32`) |
| `crates/patchbay-core/src/store/snapshot.rs` | Read-only store snapshots & tolerant directory scanners (surfaces `StoreDiagnostic` instead of crashing) |
| `crates/patchbay-core/src/store/atomic.rs` & `backup.rs` | Advisory file locks (`fs4`), atomic temp-file-then-rename writes, safe recursive tree copies, per-resource backups |
| `crates/patchbay-core/src/error.rs` | `StoreError`, `FrontmatterError`, `StoreDiagnostic`, `DiagnosticKind` |

---

### 8. CLI (`patchbay-cli`)

| File | Key Symbols / Responsibilities |
|---|---|
| `crates/patchbay-cli/src/main.rs` | Entrypoint, resolves `PathContext` (`--home`, `--store`), defaults bare invocation to `discover` |
| `crates/patchbay-cli/src/cli.rs` | `Cli`, `Command` (`Discover`, `Status`, `Import`, `Diff`, `Sync`, `Rollback`), `PlanArgs`, `ImportArgs`, `SyncArgs`, `RollbackArgs` |
| `crates/patchbay-cli/src/commands.rs` | Command dispatch & thin handlers calling `patchbay-core` / `patchbay-adapters` |
| `crates/patchbay-cli/src/format/` | `discovery.rs`, `status.rs`, `sync.rs`, `mod.rs` — human-readable terminal formatting |
| `crates/patchbay-cli/tests/cli_e2e_tests.rs` | Sandboxed binary end-to-end tests |

---

### 9. Explicit State-Machine Linting (`patchbay-lint`)

Runs automatically in `cargo test --workspace` and directly via `cargo run -p patchbay-lint`.

| File | Enforced Rules |
|---|---|
| `crates/patchbay-lint/src/lib.rs` | `multiple-state-bools`, `lifecycle-bool-with-option`, `parallel-optional-state`, `confirm-option-state`, `stringly-typed-state`, `inflight-activity-split` (escape hatch: `// patchbay-lint: allow(<rule>)` immediately above struct) |
| `crates/patchbay-lint/tests/workspace_lint.rs` | Runs `lint_workspace` over all non-test source files under `crates/` |
| `Cargo.toml` | `[workspace.lints.clippy]` enforces `struct_excessive_bools = "warn"` and `fn_params_excessive_bools = "warn"` |

---

## Cross-Cutting Change Checklists

### Adding a new interactive UI action
1. Add a `Command` variant and `Command::activity()` mapping in `crates/patchbay-app/src/worker/mod.rs`.
2. Handle the command in `Engine::run` (`crates/patchbay-app/src/worker/engine.rs`) by calling `patchbay-core` / `patchbay-adapters` (no domain logic in UI).
3. Add a state handler method in `crates/patchbay-app/src/state/{mod,skills,prompts,review}.rs` (use explicit enums for multi-step states so `patchbay-lint` stays green).
4. Wire the widget with a unique `.key(...)` (never containing `/`), `.role(...)`, and `.label(...)` in `crates/patchbay-app/src/ui/`.
5. Add a headless `rune::Runtime` test in `crates/patchbay-app/src/tests/` and verify via `--script` + `--tree` + `--chrome`.
6. Update this feature map and `.agents/skills/patchbay-app-testing/SKILL.md` (§5 keys), then run `.agents/skills/patchbay-feature-map-sync/scripts/check_drift.py`.

### Adding a new target coding agent
1. Add the variant to `AgentId` and `AgentId::ALL` in `crates/patchbay-core/src/model.rs`.
2. Implement `AgentAdapter` and register it in `builtin_adapters()` in `crates/patchbay-adapters/src/adapters.rs`.
3. Add the CLI `AgentArg` variant in `crates/patchbay-cli/src/cli.rs`.
4. Update fixed per-agent arrays (`[bool; 3]`, `[TargetState; 3]`, `agent_index`) in `crates/patchbay-app/src/snapshot/` and agent pills/tabs in `crates/patchbay-app/src/ui/`.
5. Update this feature map, `.agents/skills/patchbay-app-testing/SKILL.md`, `scripts/seed_sandbox.sh`, and `AGENTS.md`, then run `.agents/skills/patchbay-feature-map-sync/scripts/check_drift.py`.

### Adding a new Rune debug/screenshot scene
1. Register `("scene-name", |s: &mut State| { ... })` in `AppSpec.scenes` inside `crates/patchbay-app/src/main.rs` (explicit `&mut State` annotation required).
2. Verify with `cargo build -p patchbay-app && ./target/debug/patchbay-app --list-scenes` and render with `--scene scene-name --snap /tmp/out.png --realtime --at 0.6 --chrome`.
3. Add the scene name to §1 of this feature map and §3 of `.agents/skills/patchbay-app-testing/SKILL.md`, then run `.agents/skills/patchbay-feature-map-sync/scripts/check_drift.py`.
