# PatchBay

PatchBay is a native desktop control plane built with Rust and [Rune](https://github.com/anomalyco/rune) for managing coding agent configurations from one place.

**Current MVP focus:** Managing **Skills** (`SKILL.md` directories) and **Global System Prompts / Rules** (`AGENTS.md`, `GEMINI.md`, steering files) across **Antigravity**, **OpenCode**, and **Kiro**—with per-agent toggles, diff previews, atomic sync, and rollback.

See [docs/mvp-scope.md](docs/mvp-scope.md) for the full MVP scope, verified agent paths, and architecture notes.

## Workspace Layout

| Crate | Role | Docs |
|---|---|---|
| `patchbay-core` | Canonical domain model, store, sync planner, diffing, manifest & backups | [README](crates/patchbay-core/README.md) · [AGENTS](crates/patchbay-core/AGENTS.md) |
| `patchbay-adapters` | Per-agent discovery and target mapping (`Antigravity`, `OpenCode`, `Kiro`) | [README](crates/patchbay-adapters/README.md) · [AGENTS](crates/patchbay-adapters/AGENTS.md) |
| `patchbay-cli` | Thin CLI for discovery, import, diff, and sync | [README](crates/patchbay-cli/README.md) · [AGENTS](crates/patchbay-cli/AGENTS.md) |
| `patchbay-app` | Native Rune desktop UI and background worker | [README](crates/patchbay-app/README.md) · [AGENTS](crates/patchbay-app/AGENTS.md) |

## Quickstart

```sh
# Run all workspace tests (including headless Rune UI tests)
cargo test --workspace

# Run read-only local agent discovery via CLI
cargo run -p patchbay-cli

# Launch the Rune desktop app
cargo run -p patchbay-app
```

## Notes on Rune

PatchBay pins `anomalyco/rune` to a specific `dev` commit in the root [Cargo.toml](Cargo.toml) alongside its required `[patch.crates-io]` overrides. When bumping Rune, keep all Rune git `rev` entries in `Cargo.toml` synchronized.
