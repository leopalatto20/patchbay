# Backups and rollback

Every sync and every rollback first captures a backup snapshot of the targets it touches. The Backups tab lists the retained snapshots. `Rollback last` in the header restores the newest one after a two-step confirmation. Each backup card's `Restore` button restores that specific snapshot, with its own confirmation.

## Sub-features

- `backups.list`: snapshot cards on the Backups tab, plus the count in the tab label.
- `backups.rollback-last`: `Rollback last`, then `Confirm rollback` or `Cancel`.
- `backups.restore`: on a card, `Restore`, then `Confirm restore` or `Cancel`.
- `backups.pre-rollback`: a rollback adds a `pre-rollback` snapshot.

## How to get to it (user POV)

- Review & Sync, then the `Backups (N)` tab, or the scene `review-backups`.
- `Rollback last` in the Review header, shown only once a backup exists.
- `View N backups` in the In-sync empty state.

## Driving it with pbverify

Preconditions: `--with-backup` seed, ideally after the apply recipe in [review-sync.md](review-sync.md) so there is something to undo. Keys: `review-tab-backups`, `backup-list`, `backup-card-<id>`, `backup-restore-<id>`, `backup-confirm-<id>`, `backup-cancel-<id>`, `rollback-last`, `rollback-last-confirm`, `rollback-last-cancel`.

- List: run `--scene review-backups --prefix backup-restore-`. It shows one `backup-restore-<id>` per snapshot, matching `pbverify.py cli … -- rollback --list`.
- Rollback last: save `files` before apply as `pre.txt`, apply, then
  ```json
  [
    {"t": 0.3, "type": "click", "key": "nav-review", "wait_s": 3.0},
    {"t": 0.6, "type": "click", "key": "rollback-last", "wait_s": 3.0},
    {"t": 0.9, "type": "click", "key": "rollback-last-confirm", "wait_s": 3.0}
  ]
  ```
  Result: `files` equals `pre.txt` exactly. `rollback --list` shows a new `reason=pre-rollback` entry, and Review is back to `Blocked (1 conflict)`.
- Restore a specific snapshot: read `<id>` from the list step. Click `review-tab-backups`, then `backup-restore-<id>`, then `backup-confirm-<id>`, each with `wait_s`. Prove the result with a `files` diff.
- Cancel path: click `rollback-last`, then `rollback-last-cancel`. Run with `--expect rollback-last --absent rollback-last-confirm`, and the `files` diff is empty.

## Gotchas

- Snapshot ids change every run. Never copy an id from another sandbox or from this file.
- Switching views cancels an armed confirmation, so click confirm in the same view.
