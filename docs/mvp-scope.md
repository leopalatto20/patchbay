# PatchBay — Scope & Target Agents

## Target Agents

| Agent | Global Skills Path | Global System Prompt / Rules Path | Constraints |
|---|---|---|---|
| **Antigravity** | `~/.gemini/config/skills/<name>/` | `~/.gemini/config/GEMINI.md` | 24 KB per-file rule cap; 20k-token aggregate rules budget. |
| **OpenCode** | `~/.config/opencode/skills/<name>/` | `~/.config/opencode/AGENTS.md` | Also scans `~/.agents/skills/` implicitly. |
| **Kiro** | `~/.kiro/skills/<name>/` | `~/.kiro/steering/patchbay-<slug>.md` | Multi-file directory; unmanaged steering files/symlinks must be preserved. |

> **Shared pool:** `~/.agents/skills/` is scanned during discovery as a shared/importable source to surface existing skills and detect duplicates across agents.

## Scope

### In Scope
1. **Skills Management** — Canonical storage (`~/.config/patchbay/skills/<name>/` with `SKILL.md` YAML frontmatter), per-agent toggles, symlink (default) or copy sync, and cross-agent discovery/import.
2. **Global System Prompts / Rules** — Ordered composable Prompt Modules with per-agent toggles, single-file rendering for OpenCode and Antigravity (with 24 KB warnings), multi-file syncing for Kiro, and discovery/import.
3. **Safe Sync Engine** — Deterministic `SyncPlan` with unified diffs, atomic writes (temp file + rename), timestamped pre-sync backups, manifest-based drift detection, and rollback.
4. **Rune Desktop UI + Thin CLI** — `patchbay-cli` (`discover`, `status`, `import`, `diff`, `sync`, `rollback`) and `patchbay-app` (Skills, Prompts, and Review/Sync views backed by an off-UI-thread worker).

### Out of Scope
- MCP server management and secrets/env-profile resolution (core stays resource-typed for future additions).
- Project-scoped workspaces in the UI (`Scope::Project(PathBuf)` is modeled in `patchbay-core`; UI exposes `Global` first).
- Hooks, workflows, plugins, and Windows-specific packaging.
