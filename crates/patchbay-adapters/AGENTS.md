# patchbay-adapters

- **Respect agent constraints:** Surface agent-specific limits (such as Antigravity's 24 KB per-file rule cap or OpenCode's `~/.agents/skills/` shared scan) as structured warnings/metadata rather than silently truncating or duplicating.
- **Keep agent-specific rules on `AgentAdapter`:** Encapsulate per-agent paths, prompt targets, and behaviors (such as `scans_shared_skills_pool()`) on `AgentAdapter` implementations registered in `builtin_adapters()`, rather than matching `AgentId` variants across discovery/render logic. (Adding a new agent still requires adding its `AgentId` variant in `patchbay-core` and updating fixed per-agent UI arrays in `patchbay-app`.)
