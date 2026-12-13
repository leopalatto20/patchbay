# Review and Apply Sync

Review & Sync lists every pending change PatchBay would make to agent directories, grouped by agent with create, update, and remove counts. Selecting a row shows its diff. Targets that already exist and are not managed by PatchBay appear as conflicts and block Apply until the user picks `Replace unmanaged`. `Apply N changes` writes all agents atomically, takes a backup first, and leaves the view `In sync`.

## Sub-features

- `review.list`: op rows `op-<agent>:<path>` and conflict rows `conflict-<agent>:<path>`, plus the summary chips.
- `review.filter`: `All`, `AG`, `OC`, `Kiro`.
- `review.diff`: the selected row's unified diff, symlink target, or directory diff.
- `review.adopt`: `Replace unmanaged` approves a conflicting target.
- `review.apply`: `Apply N changes`, or `Blocked (N conflicts)` while unresolved conflicts exist.
- `review.in-sync`: the empty state after apply, with `View N backups`.

## How to get to it (user POV)

- Sidebar `Review & Sync`, the header CTA `Review & Sync (N)`, or the scene `review`.
- The header holds `Changes` / `Backups`, `Rescan`, `Rollback last`, and `Apply …`.

## Driving it with pbverify

Preconditions: `--with-backup` seed. Keys: `review-tab-changes`, `review-rescan`, `apply-sync`, `review-filter-{all,antigravity,opencode,kiro}`, `op-<row>`, `conflict-<row>`, `adopt-<row>`, `review-diff-pane`, `review-in-sync`, `in-sync-view-backups`, `notice`. `<row>` is `<agent>:<~path with / replaced by _>`.

- Blocked state: run `--scene review --expect-text apply-sync="Blocked (1 conflict)" --expect conflict-kiro:~_.kiro_steering_patchbay-security.md`. The output lists 5 `op-*` rows.
- Adopt and apply: snapshot `files` first, then
  ```json
  [
    {"t": 0.3, "type": "click", "key": "nav-review", "wait_s": 3.0},
    {"t": 0.6, "type": "click", "key": "adopt-kiro:~_.kiro_steering_patchbay-security.md", "wait_s": 3.0},
    {"t": 1.6, "type": "click", "key": "apply-sync", "wait_s": 3.0}
  ]
  ```
  Run with `--expect review-in-sync --expect-text notice="Applied 6 change(s)"`. Result: the `files` diff shows updated `GEMINI.md`, `AGENTS.md`, and `patchbay-base-rules.md`, the replaced `patchbay-security.md`, and new symlinks `~/.config/opencode/skills/code-review` and `~/.kiro/skills/rust-testing`. `~/.kiro/steering/team-external.md` is unchanged. `pbverify.py cli … -- status` reports `Up to date`.
- Diff: click an `op-*` row and run with `--expect review-diff-pane`. Look at the PNG for hunks.

## Gotchas

- The sandbox path must match the one used for seeding (`/tmp/...`, not `/private/tmp/...`). Otherwise every managed target shows as `CONFLICT` or `REMOVE FILE /tmp/...`, which is a harness error, not a product bug.
- After `adopt-*` the worker re-plans. Clicking `apply-sync` before re-planning finishes leaves it disabled, so keep a gap of about 1 s.
- `apply-sync` is disabled (`--expect-state apply-sync=disabled`) both when nothing is pending and when conflicts exist. Read its label to tell the two apart.
