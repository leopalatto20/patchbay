# patchbay-core

Canonical domain model and sync engine for PatchBay.

## Role

`patchbay-core` owns everything that is independent of any specific coding agent or user interface:
- **Domain types:** `AgentId`, `ResourceKind`, `Scope` (`Global` / `Project`), `SyncStrategy`, `PathContext`, `Slug`, `Skill`, `SkillMeta`, `PromptModule`, `StoreSnapshot`, `PatchbayStore`, `SyncPlan`, and `SyncManifest`.
- **Canonical store:** Reading and writing PatchBay's own store (`~/.config/patchbay/`), including `SKILL.md` frontmatter parsing and composable prompt modules (`src/store/`).
- **Sync planning & execution:** Target observation, deterministic sync plans, unified diffs, atomic apply, manifest tracking, and backups/rollbacks (`src/sync/`).

## Non-Goals

- No agent-specific paths or discovery logic (lives in `patchbay-adapters`).
- No CLI argument parsing or terminal formatting (lives in `patchbay-cli`).
- No Rune or UI dependencies (lives in `patchbay-app`).

## Testing

```sh
cargo test -p patchbay-core
```
