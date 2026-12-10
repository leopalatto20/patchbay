# patchbay-core — Agent Guide

## Role

Owns PatchBay's canonical data model, local store, `SKILL.md` / prompt parsing, sync planner, unified diffing, manifest tracking, and backup/rollback logic.

## Rules

- **Zero UI or adapter coupling:** Never add dependencies on `rune`, `patchbay-adapters`, `patchbay-cli`, or `patchbay-app`.
- **Injectable paths only:** All filesystem operations must take `&PathContext` (or explicit `&Path`), never read `HOME` directly inside library logic.
- **Model `Scope` up front:** Keep `Scope::Global` and `Scope::Project(PathBuf)` in core APIs even while the MVP UI only exposes `Global`.
- **Safe writes:** File mutations must be atomic (write temp file in target directory, then rename) and backed up before overwriting existing user files.
- **Deterministic output:** Rendered prompt files, sync plans, and diffs must be deterministically ordered so repeated plans produce zero spurious diffs.
- **Unit test everything in temp dirs:** Every planner, parser, and store behavior must have isolated unit tests using temporary directories.

## Module Map

- `src/lib.rs` — crate root with grouped flat re-exports (`patchbay_core::*`).
- `src/model.rs`, `src/slug.rs`, `src/paths.rs`, `src/error.rs` — core domain types (`AgentId`, `ResourceKind`, `Scope`, `StoreSnapshot`), `Slug` validation & `normalize_slug`, `PathContext` / `StoreLayout` / `ScopeLayout`, and error/diagnostic enums.
- `src/frontmatter.rs`, `src/skill.rs`, `src/prompt.rs` — YAML frontmatter splitting/extraction, `SKILL.md` parsing, and prompt parsing/rendering.
- `src/toml_util.rs` — shared versioned TOML parsing/serialization (`SCHEMA_VERSION`).
- `src/store/` — canonical store (`PatchbayStore`):
  - `mod.rs` — init, settings, sync delegators, shared helpers.
  - `snapshot.rs` — read-only snapshots, strict loaders, tolerant directory scanners.
  - `skills.rs` / `prompts.rs` — CRUD, enablement, and prompt ordering.
  - `schema.rs` — `config.toml`, `catalog.toml`, and `scope.toml` codecs.
  - `atomic.rs` / `backup.rs` — advisory locks, atomic writes, safe tree copies, per-resource backups.
- `src/sync/` — deterministic sync engine:
  - `types.rs`, `manifest.rs` — plan/op/conflict/warning types and `manifest.toml` persistence.
  - `observe.rs` — read-only target observation and `hash_dir_tree`.
  - `diff.rs` — unified file and directory diffs.
  - `planner.rs` — read-only `plan_sync`.
  - `apply.rs`, `rollback.rs`, `fs_ops.rs` — atomic apply with TOCTOU checks, rollback, and in-parent filesystem primitives.
  - `backup.rs` — timestamped sync snapshot capture, listing, and retention pruning.
- `tests/store_tests.rs`, `tests/sync_tests.rs` — isolated temp-dir integration tests.
