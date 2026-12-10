# patchbay-cli (`patchbay`)

Thin command-line interface for PatchBay.

## Role

`patchbay-cli` exposes `patchbay-core` and `patchbay-adapters` via the `patchbay` binary for fast development iteration, scripting, and verification without launching the GUI.

## Subcommands

Invoking `patchbay` with no subcommand defaults to `discover`. `--agent` is repeatable and accepts `antigravity`, `opencode`, or `kiro`.

- `patchbay discover` — read-only scan of Antigravity, OpenCode, Kiro, and `~/.agents/skills/`.
- `patchbay status [--agent <agent>]` — read-only summary of detected agents, managed vs. unmanaged skills/prompts, pending syncs, drift, and retained backups.
- `patchbay import [--dry-run] [--replace | --fail-on-conflict] [--disabled] [--include-external-symlinks]` — pull discovered skills and global prompts into PatchBay's canonical store.
- `patchbay diff [--agent <agent>] [--adopt] [--force]` — preview exact file, symlink, and directory changes without touching disk.
- `patchbay sync [--agent <agent>] [--dry-run] [--adopt] [--force]` — apply planned changes with automatic pre-sync backups.
- `patchbay rollback [--list | [SNAPSHOT_ID] [--force] [--no-safety-backup]]` — list retained sync backups or restore a previous snapshot.

## Global Options

- `--home <PATH>` — override `$HOME` (useful for testing against sandboxed fixtures).
- `--store <PATH>` — override PatchBay's canonical store directory (defaults to `<home>/.config/patchbay`).

## Usage

```sh
cargo run -p patchbay-cli -- status
cargo run -p patchbay-cli -- diff
cargo run -p patchbay-cli -- sync --dry-run
```
