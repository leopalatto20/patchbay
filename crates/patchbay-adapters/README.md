# patchbay-adapters

Coding agent adapters, read-only cross-agent discovery, non-destructive import, and target rendering:

- **Antigravity:** `~/.gemini/config/skills/`, `~/.gemini/config/GEMINI.md` (24 KB cap)
- **OpenCode:** `~/.config/opencode/skills/`, `~/.config/opencode/AGENTS.md` (also scans `~/.agents/skills/`)
- **Kiro:** `~/.kiro/skills/`, `~/.kiro/steering/*.md`

```sh
cargo test -p patchbay-adapters
```
