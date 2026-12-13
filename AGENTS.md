# PatchBay

Native desktop control plane (Rust + [Rune](https://github.com/anomalyco/rune)) for managing coding agent **Skills** and **Global System Prompts / Rules** across **Antigravity**, **OpenCode**, and **Kiro**.

## Where to Look

- Sandbox verification recipes (app & CLI): [.agents/skills/verify-patchbay/SKILL.md](.agents/skills/verify-patchbay/SKILL.md) and [.agents/skills/verify-patchbay/features/README.md](.agents/skills/verify-patchbay/features/README.md)
- Crate guides: [patchbay-core](crates/patchbay-core/AGENTS.md), [patchbay-adapters](crates/patchbay-adapters/AGENTS.md), [patchbay-cli](crates/patchbay-cli/AGENTS.md), [patchbay-app](crates/patchbay-app/AGENTS.md)

## Global Rules

- Keep `patchbay-cli` and `patchbay-app` as thin shells over `patchbay-core` and `patchbay-adapters`.
- Never clobber unmanaged user files or symlinks inside target agent directories; only mutate targets tracked in PatchBay's manifest or explicitly approved via diff preview.
- Never read or write the developer's real `$HOME` in automated tests; always inject a temporary `PathContext`.
- Keep all `anomalyco/rune` git `rev` pins and `[patch.crates-io]` entries in root `Cargo.toml` on the exact same commit.
- When a user-facing feature changes how a user reaches it, update its file in `.agents/skills/verify-patchbay/features/` (periodic upkeep: [.agents/skills/maintain-verification-skill/SKILL.md](.agents/skills/maintain-verification-skill/SKILL.md)).
