# patchbay-cli (`patchbay`)

Thin CLI over `patchbay-core` and `patchbay-adapters`. Invoking `patchbay` with no subcommand defaults to `discover`. `--agent` is repeatable (`antigravity`, `opencode`, `kiro`).

## Subcommands

- `patchbay discover` — read-only scan of Antigravity, OpenCode, Kiro, and `~/.agents/skills/`.
- `patchbay status [--agent <agent>]` — read-only summary of detected agents, managed vs. unmanaged items, pending syncs, drift, and retained backups.
- `patchbay import [--dry-run] [--replace | --fail-on-conflict] [--disabled] [--include-external-symlinks]` — import discovered skills and global prompts into the canonical store.
- `patchbay diff [--agent <agent>] [--adopt] [--force]` — preview exact file, symlink, and directory changes without touching disk.
- `patchbay sync [--agent <agent>] [--dry-run] [--adopt] [--force]` — apply planned changes with automatic pre-sync backups.
- `patchbay rollback [--list | [SNAPSHOT_ID] [--force] [--no-safety-backup]]` — list retained sync backups or restore a previous snapshot.

## Global Options

- `--home <PATH>` — override `$HOME`.
- `--store <PATH>` — override the canonical store directory (defaults to `<home>/.config/patchbay`).

```sh
cargo run -p patchbay-cli -- status
cargo run -p patchbay-cli -- diff
cargo run -p patchbay-cli -- sync --dry-run
```
