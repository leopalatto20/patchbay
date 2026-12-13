# CLI

`patchbay` is the scriptable surface for the same store and sync engine. `discover` scans agent directories read-only. `status` summarizes agents, managed and unmanaged items, pending ops, drift, and collisions. `import` copies discovered skills and prompts into the store. `diff` previews pending changes. `sync` applies them, taking a backup first. `rollback` lists or restores backups. Running it with no subcommand is the same as `discover`.

## Sub-features

- `cli.discover`: read-only scan of all agents and `~/.agents/skills`.
- `cli.status`: read-only summary that never creates a store.
- `cli.import`: `--dry-run`, then a real import.
- `cli.diff`: read-only pending changes.
- `cli.sync`: applies immediately. `--dry-run` previews, `--adopt` approves unmanaged collisions, `--force` overwrites drifted targets, and `--agent` (repeatable) limits the scope.
- `cli.rollback`: `--list`, or restores the newest snapshot.

## How to get to it (user POV)

- `./target/debug/patchbay [--home PATH] [--store PATH] <subcommand>`. `--help` works on every subcommand.

## Driving it with pbverify

Preconditions: `--with-backup` seed unless noted. Every command runs as `$V/pbverify.py cli --sandbox "$SANDBOX" --out "$RUN" --name <n> -- <args>`.

- `-- status`: exit 0, `Pending ops: 5`, `Collisions:  1`, and the collision path `~/.kiro/steering/patchbay-security.md`.
- `-- sync --dry-run`: prints the plan. On this seed it exits **1** with `error: sync aborted due to 1 blocking conflict(s); no files were modified`. A `files` diff around it is empty.
- `-- sync`: exit 1 with the same error and a hint to re-run with `--adopt`. The `files` diff is empty.
- `-- sync --adopt`: exit 0. Then `-- status` reports `Up to date`, and `-- rollback --list` has one more snapshot.
- `-- rollback`: exit 0. The `files` listing matches the one taken before `sync --adopt`.
- On the default seed, `-- import --dry-run` lists candidates and leaves `files` unchanged. `-- import` then creates the imported skills under `~/.config/patchbay/skills/`.

## Gotchas

- `sync` has no `--yes`; it applies immediately. `unexpected argument '--yes'` means a wrong flag, not a bug.
- Never call the CLI without `--home`. `pbverify.py cli` injects it, and a raw call would touch the real `$HOME`.
- Do not pipe CLI or app output through `| tail` without `set -o pipefail`, or failures are lost.
- Unresolved conflicts make `sync` exit 1 even with `--dry-run`. Read the exit code from `<name>.cli.txt`, not from a pipeline.
