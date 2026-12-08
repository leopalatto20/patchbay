# patchbay-adapters — Agent Guide

## Role

Implements the `AgentAdapter` trait and all agent-specific path resolution, discovery, and target rendering rules for Antigravity, OpenCode, and Kiro.

## Rules

- **Strict path injection:** Every adapter method must derive paths from `&PathContext` (never call `std::env::var("HOME")` or `dirs` directly).
- **Preserve unmanaged files and symlinks:** Never overwrite, unlink, or delete files/symlinks in an agent directory that are not tracked in PatchBay's manifest (for example, external symlinks in `~/.kiro/steering/`).
- **Respect agent constraints:** Surface agent-specific limits (such as Antigravity's 24 KB per-file rule cap or OpenCode's `~/.agents/skills/` shared scan) as structured warnings/metadata rather than silently truncating or duplicating.
- **Keep adapters self-contained:** Adding a new coding agent should only require implementing `AgentAdapter` and registering it in `builtin_adapters()`, without changing `patchbay-core` or `patchbay-app` views.
- **Fixture-backed tests:** Test each adapter against temp directories and anonymized fixtures covering symlinks, unmanaged files, and missing directories.
