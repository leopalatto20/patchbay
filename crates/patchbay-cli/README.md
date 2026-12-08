# patchbay-cli

Thin command-line interface for PatchBay.

## Role

`patchbay-cli` exposes `patchbay-core` and `patchbay-adapters` over the terminal for fast development iteration, scripting, and verification without launching the GUI.

Planned MVP subcommands:
- `discover` / `status` — inspect detected agents, skills, and prompt targets (read-only).
- `import` — pull existing skills and global system prompts into PatchBay's canonical store.
- `diff` — preview exact file and symlink changes before syncing.
- `sync` — apply planned changes with automatic backups.

## Usage

```sh
cargo run -p patchbay-cli
```
