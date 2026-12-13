# patchbay-app — Agent Guide

## Role

Native Rune desktop frontend for PatchBay: UI state, views, interactions, and the background worker bridging `patchbay-core` and `patchbay-adapters`.

## Rules

- **No domain logic in views:** Never implement filesystem parsing, diff generation, or sync logic inside Rune `view` functions or event callbacks; delegate to `patchbay-core` and `patchbay-adapters`.
- **Keep the UI thread non-blocking:** Rune runs a single-threaded frame pipeline (`RuntimeCore`); run all disk I/O, discovery, and sync execution off the UI thread and pass immutable snapshots back to UI state.
- **Forbid `unsafe`:** Keep `#![forbid(unsafe_code)]` at the crate root.
- **Stable keys and accessibility:** Assign explicit `.key(...)`, `.role(...)`, and `.label(...)` to interactive elements so both screen readers and headless `rune::Runtime` tests can target them reliably.
- **No `/` in keys:** Rune treats `/` as a key-path separator; sanitize any key derived from a path (see `row_key()` in `src/snapshot/review.rs`).
- **Scene closures:** annotate new `AppSpec.scenes` closures as `|s: &mut State| ...` to avoid `E0282`.
- **Headless UI tests required:** Every new interactive flow or view should include a `rune::Runtime` unit test using fixture state (never reading `$HOME`).
- Cut taglines, helper text and secondary labels. If a screen needs them to make sense, fix the layout.

## Module Map

- `src/main.rs` — `#![forbid(unsafe_code)]`, `AppSpec`, titlebar chrome, and screenshot/debug scenes.
- `src/snapshot/` — immutable UI data model & builders:
  - `mod.rs` — pure UI structs/enums (`AppSnapshot`, `SkillCard`, `PromptCard`, `ReviewModel`, `BackupCard`); zero filesystem I/O.
  - `build.rs` & `review.rs` — **worker-only** projection from `patchbay-core`/`patchbay-adapters` into `AppSnapshot` / `ReviewModel`.
  - `preview.rs` — UI-thread live prompt preview rendering from unsaved drafts.
- `src/worker/` — off-UI-thread I/O bridge:
  - `mod.rs` — protocol types (`Activity`, `Command`, `Notice`, `WorkerEvent`) and `Worker` handle (`rune::task::serve`).
  - `engine.rs` — worker-thread `Engine` (zero Rune imports).
- `src/state/` — UI state & handlers:
  - `mod.rs` — `State`, navigation/filter enums, worker bridge, optimistic toggles, Rune `setup`/`poll`.
  - `skills.rs`, `prompts.rs`, `review.rs` — per-view state methods and commands.
- `src/ui/` — pure Rune views:
  - `mod.rs` — app shell (`view`, `top_bar`, `sidebar`, `status_bar`, shared headers).
  - `widgets.rs` — `Palette`, typography constants, `Tone`, and reusable controls (`pill`, `badge`, `button`, `agent_toggle`, `agent_pill`, `segment_tab`, `scrollable_code_block`).
  - `skills.rs` — Skills list, search/filters, canonical & unmanaged cards.
  - `prompts/` — `mod.rs` (module stack & workbench chrome), `editor.rs`, `preview.rs`.
  - `review/` — `mod.rs` (header & toolbar), `changes.rs`, `diff.rs`, `backups.rs`.
- `src/tests/` — headless tests (`mod.rs`, `fixtures.rs`, `skills_ui_tests.rs`, `prompts_ui_tests.rs`, `review_ui_tests.rs`, `worker_tests.rs`).
