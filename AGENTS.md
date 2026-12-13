# PatchBay

PatchBay is a native desktop application built with Rust and [Rune](https://github.com/anomalyco/rune) that acts as a centralized control plane for managing coding agent configurations. Currently focused on **Skills** and **Global System Prompts / Rules** across **Antigravity**, **OpenCode**, and **Kiro**.

## Where to Look

- Driving and verifying the app & CLI in a sandbox HOME, with per-feature recipes: [.agents/skills/verify-patchbay/SKILL.md](.agents/skills/verify-patchbay/SKILL.md) and [.agents/skills/verify-patchbay/features/README.md](.agents/skills/verify-patchbay/features/README.md)
- MVP scope, verified local paths, and build sequence: [docs/mvp-scope.md](docs/mvp-scope.md)
- Canonical domain model, store, sync engine, diffs, and backups: [crates/patchbay-core/AGENTS.md](crates/patchbay-core/AGENTS.md)
- Agent discovery and target adapters (Antigravity, OpenCode, Kiro): [crates/patchbay-adapters/AGENTS.md](crates/patchbay-adapters/AGENTS.md)
- Thin CLI entrypoint for discovery, import, diff, and sync: [crates/patchbay-cli/AGENTS.md](crates/patchbay-cli/AGENTS.md)
- Rune desktop UI, views, state, and headless UI tests: [crates/patchbay-app/AGENTS.md](crates/patchbay-app/AGENTS.md)

## Global Rules

- Keep strict crate boundaries: `patchbay-core` has no adapter or UI dependencies; `patchbay-adapters` has no UI dependencies; `patchbay-cli` and `patchbay-app` stay thin shells over core + adapters.
- Never clobber unmanaged user files or symlinks inside target agent directories; only mutate targets tracked in PatchBay's manifest or explicitly approved via diff preview.
- Never read or write the developer's real `$HOME` in automated tests; always inject a temporary `PathContext`.
- Keep all `anomalyco/rune` git `rev` pins and `[patch.crates-io]` entries in root `Cargo.toml` on the exact same commit.
- Model stateful lifecycles, modes, and multi-step confirmations as explicit Rust enums (or typestate phases) rather than coupled booleans, parallel `Option`s, or stringly-typed keys; enforced automatically by `cargo run -p patchbay-lint`, `cargo test -p patchbay-lint`, and workspace Clippy lints (`struct_excessive_bools`, `fn_params_excessive_bools`).
- When a user-facing feature is added, removed, or changes how a user reaches it, update its file in `.agents/skills/verify-patchbay/features/`. Internal refactors need no doc changes; periodic upkeep runs through [.agents/skills/maintain-verification-skill/SKILL.md](.agents/skills/maintain-verification-skill/SKILL.md).
