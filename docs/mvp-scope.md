# PatchBay — MVP Scope & Architecture

## Overview

PatchBay is a native desktop control plane (Rust + [Rune](https://github.com/anomalyco/rune)) for managing coding agent **Skills** and **Global System Prompts / Rules** from one canonical store, with per-agent toggles, diff previews, atomic sync, and rollback.

This document defines the MVP scope, target agents, architectural constraints, workspace layout, and build sequence.

---

## Target Agents (MVP)

Paths below were verified against this machine's local setup (and will be overridable per adapter in PatchBay settings):

| Agent | Global Skills Path | Global System Prompt / Rules Path | Observed Local Notes |
|---|---|---|---|
| **Antigravity** | `~/.gemini/config/skills/<name>/` | `~/.gemini/config/GEMINI.md` (or `AGENTS.md`, `rules/*.md`) | Currently symlinks skills from `~/.agents/skills/`; enforces a 24 KB per-file rule cap and 20k-token aggregate rules budget. |
| **OpenCode** | `~/.config/opencode/skills/<name>/` *(also scans `~/.agents/skills/`)* | `~/.config/opencode/AGENTS.md` | Has `~/.config/opencode/AGENTS.md` directly; no `skills/` dir yet since it picks up `~/.agents/skills/`. |
| **Kiro** | `~/.kiro/skills/<name>/` | `~/.kiro/steering/*.md` | Currently symlinks skills from `~/.agents/skills/`; has unmanaged external symlinks in `~/.kiro/steering/` that must be preserved. |

> **Shared pool:** `~/.agents/skills/` is scanned during discovery as a shared/importable source so PatchBay can surface existing skills and detect duplicates across OpenCode, Antigravity, and Kiro.

---

## MVP Scope

### In Scope
1. **Skills Management**
   - Canonical skill storage in PatchBay's store (`~/.config/patchbay/skills/<name>/`, containing `SKILL.md` + optional `scripts/`, `references/`, `examples/`, `resources/`).
   - Parse `SKILL.md` YAML frontmatter (`name`, `description`).
   - Per-agent enable/disable toggles (Antigravity, OpenCode, Kiro).
   - Sync via **symlink** (default on macOS) or **copy** (configurable per agent).
   - Discover & import existing/unmanaged skills from target agents and `~/.agents/skills/`.
2. **Global System Prompts / Rules**
   - Composable **Prompt Modules** (Markdown files with deterministic ordering + per-agent enable/disable toggles).
   - **Single-file rendering** for OpenCode (`~/.config/opencode/AGENTS.md`) and Antigravity (`~/.gemini/config/GEMINI.md` or `AGENTS.md`), with size/budget warnings for Antigravity's 24 KB cap.
   - **Multi-file syncing** for Kiro (`~/.kiro/steering/patchbay-<slug>.md`), leaving unmanaged steering files/symlinks untouched.
   - Discover & import existing global `AGENTS.md` / `GEMINI.md` / steering files into PatchBay.
3. **Safe Sync Engine**
   - Compute a deterministic `SyncPlan` (create/update/remove file or symlink) with unified text diffs before touching disk.
   - Atomic file writes (temp file + rename) and timestamped backups before every apply.
   - Sync manifest tracking PatchBay-managed targets + content hashes for drift detection.
4. **Rune Desktop UI + Thin CLI**
   - `patchbay-cli`: `status`, `discover`, `import`, `diff`, `sync` for fast testing and scripting.
   - `patchbay-app`: Rune + `rune-kit` desktop app with Skills, System Prompts, and Diff/Sync views backed by an off-UI-thread worker.

### Explicitly Out of Scope for MVP
- MCP server management and secrets/env-profile resolution (not needed for current workflow; core architecture stays resource-typed so they can be added later if needed).
- Project-scoped workspaces in the UI (modeled as `Scope::Global | Scope::Project(PathBuf)` in `patchbay-core` from day one, UI exposes Global first).
- Hooks, workflows, plugins, and Windows-specific packaging.

---

## Architectural Constraints

1. **Non-destructive ownership:** PatchBay tracks what it manages in a local sync manifest. Any unmanaged file or symlink in an agent directory (e.g., an external symlink in `~/.kiro/steering/`) must never be modified or deleted without explicit user action.
2. **Testable, injectable paths:** Adapters never call `dirs::home_dir()` directly; they receive a `PathContext` so every adapter can be tested against temp directories and fixtures without touching real configs.
3. **UI/domain separation:** `patchbay-core` and `patchbay-adapters` have zero dependency on Rune. Because Rune uses a single-threaded frame pipeline (`RuntimeCore`), all filesystem I/O, scanning, and syncing run on a background worker and send immutable snapshots to the UI.
4. **Rune dependency pinning:** `anomalyco/rune` is pre-release and pinned to an exact `dev` commit rev in the workspace root `Cargo.toml` alongside its required `[patch.crates-io]` overrides.
5. **Headless UI testability:** Every Rune view should stay pure-functional over state so we can exercise UI flows and layout regressions headlessly via `rune::Runtime`.

---

## Workspace Structure

```text
patchbay/
├── Cargo.toml                  # Workspace root + pinned Rune rev & [patch.crates-io]
├── docs/
│   └── mvp-scope.md            # This document
├── crates/
│   ├── patchbay-core/          # Canonical domain model (Skill, PromptModule, Scope,
│   │                           # SyncPlan, FileDiff), store, manifest, backups
│   ├── patchbay-adapters/      # AgentAdapter trait + Antigravity, OpenCode, Kiro adapters
│   ├── patchbay-cli/           # Thin CLI (status, discover, import, diff, sync)
│   └── patchbay-app/           # Rune + rune-kit desktop UI + background worker
└── fixtures/                   # Anonymized test fixtures for adapter & sync tests
```

---

## Build Sequence

1. **Workspace + Rune spike** — Scaffold the four crates, pin Rune `dev`, verify `cargo test` (including a headless Rune test) and `cargo check` pass.
2. **Core domain model & store (`patchbay-core`)** — Canonical `Skill`, `PromptModule`, `Scope`, `AgentId`, `SyncPlan`, `SyncOp`, unified diffing, manifest, and backup/restore.
3. **Adapters (`patchbay-adapters`)** — `AgentAdapter` trait + `AntigravityAdapter`, `OpenCodeAdapter`, and `KiroAdapter` with temp-dir integration tests.
4. **CLI end-to-end (`patchbay-cli`)** — Wire `discover`, `import`, `diff`, `sync`, and verify against both sandboxed fixtures and read-only scans of local configs.
5. **Rune desktop UI (`patchbay-app`)** — Background worker bridge + Skills, System Prompts, and Diff/Apply views, verified with headless Rune tests and manual macOS launch.
