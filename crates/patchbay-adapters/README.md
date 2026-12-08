# patchbay-adapters

Coding agent adapters and discovery for PatchBay.

## Role

`patchbay-adapters` translates between PatchBay's canonical model (`patchbay-core`) and each coding agent's on-disk conventions:
- **`AgentAdapter` trait:** Uniform interface for agent detection, path resolution, skill discovery, and prompt target mapping.
- **Built-in MVP adapters:**
  - `AntigravityAdapter` (`~/.gemini/config/skills/`, `GEMINI.md` with 24 KB cap)
  - `OpenCodeAdapter` (`~/.config/opencode/skills/`, `AGENTS.md`)
  - `KiroAdapter` (`~/.kiro/skills/`, `~/.kiro/steering/*.md`)

## Non-Goals

- No canonical store management or diff engine internals (lives in `patchbay-core`).
- No UI or CLI presentation code (lives in `patchbay-app` / `patchbay-cli`).

## Testing

```sh
cargo test -p patchbay-adapters
```
