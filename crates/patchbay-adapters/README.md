# patchbay-adapters

Coding agent adapters and discovery for PatchBay.

## Role

`patchbay-adapters` translates between PatchBay's canonical model (`patchbay-core`) and each coding agent's on-disk conventions:
- **`AgentAdapter` trait (`src/adapters.rs`):** Uniform interface for agent detection, path resolution, shared-pool scanning, skill discovery, and prompt target mapping.
- **Built-in MVP adapters (`src/adapters.rs`):**
  - `AntigravityAdapter` (`~/.gemini/config/skills/`, `GEMINI.md` with 24 KB cap)
  - `OpenCodeAdapter` (`~/.config/opencode/skills/`, `AGENTS.md`, implicit `~/.agents/skills/` pool)
  - `KiroAdapter` (`~/.kiro/skills/`, `~/.kiro/steering/*.md`)
- **Discovery, inspection, import, and rendering:** Read-only symlink-safe inspection (`src/fs_inspect.rs`), cross-agent discovery and slug grouping (`src/discovery/`), non-destructive import into `PatchbayStore` (`src/import/`), and target rendering / `plan_sync_for_store` (`src/render.rs`).

## Non-Goals

- No canonical store management or diff engine internals (lives in `patchbay-core`).
- No UI or CLI presentation code (lives in `patchbay-app` / `patchbay-cli`).

## Testing

```sh
cargo test -p patchbay-adapters
```
