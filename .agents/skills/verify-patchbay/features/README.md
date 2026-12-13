# PatchBay feature map

This is the maintained source for verifying PatchBay's user-facing behavior. Read this index, then use the matching feature file as the recipe. Commands assume the variables from [../SKILL.md](../SKILL.md): `V`, `SANDBOX`, `RUN`.

## Baseline preconditions

- Binaries built with `cargo build -p patchbay-app -p patchbay-cli`, and `$V/pbverify.py doctor "$SANDBOX"` prints `DOCTOR OK`.
- Every drive uses a fresh or explicitly reused `seed_sandbox.sh` HOME, never the real `$HOME`.
- **Default seed** (`seed_sandbox.sh`):
  - canonical skills `rust-testing` (AG, OC) and `code-review` (AG);
  - prompts `base-rules` (order 10, all agents) and `security` (order 20, AG and OC);
  - nothing applied yet.
  - Unmanaged items:
    - `playwright-cli` in `~/.agents/skills` (one-click import);
    - `git-workflow`, diverged between Antigravity and Kiro;
    - `broken-helper` in Kiro (no `SKILL.md`, not importable);
    - `~/.kiro/steering/team-external.md`, which must never be touched.
- **`--with-backup` seed**: the same, plus one real sync and backup. Pending changes are 5 ops and 1 conflict: `base-rules` edited, `rust-testing` enabled for Kiro, `code-review` enabled for OC, `security` enabled for Kiro, and an unmanaged `~/.kiro/steering/patchbay-security.md` in the way.

## Driving conventions

- Address controls only by element key, from the feature file or from the drive's printed key list. Keys never contain `/`. Paths in row keys use `_`, for example `op-kiro:~_.kiro_skills_rust-testing`.
- Put `"wait_s": 3.0` on every click that follows worker I/O: startup scan, toggle, import, adopt, apply, rollback.
- Treat commands and keys as literal.
- A mutation done in one drive persists in the sandbox for the next drive. Reseed to get back to baseline.

## Proof and skip reporting

- **UI proof**: the drive summary (key and state lines, exit 0, overlap 0) plus a PNG you have looked at.
- **Mutation proof**: a second, read-only view of the stored result. That can be a `pbverify.py files` diff, the file contents, or `pbverify.py cli ... status|diff|rollback --list`.
- **CLI proof**: the `.cli.txt` record (command, stdout, stderr, exit code).
- Record the feature file and entry point with each artifact.
- An unreachable path is reported with the attempted command and the unmet precondition. Never report an entry point as verified through a different one.

## Feature entry contract

Each file has an H1 and one paragraph on user-visible behavior, followed by exactly these four H2s in order:
- `Sub-features`: short IDs, one line each.
- `How to get to it (user POV)`: every entry point.
- `Driving it with pbverify`: starts with `Preconditions:` and pairs each action with a command and an observable result.
- `Gotchas`: traps that waste or invalidate a run.

Keep implementation details out. List only user paths, stable keys, required state, commands, and observable proof.

## Features

- [app-shell.md](app-shell.md): window chrome, sidebar navigation, worker status, detected agents.
- [skills.md](skills.md): browse, search, and filter skills, toggle them per agent, and import unmanaged skills.
- [prompts.md](prompts.md): create, edit, reorder, toggle, and delete system prompts, with live per-agent preview.
- [review-sync.md](review-sync.md): pending changes, diffs, unmanaged-conflict adoption, and Apply Sync.
- [backups-rollback.md](backups-rollback.md): backup list, rollback of the latest sync, and restore of a specific snapshot.
- [cli.md](cli.md): `patchbay discover|status|import|diff|sync|rollback`.
