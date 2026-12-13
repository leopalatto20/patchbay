---
name: patchbay-app-testing
description: >-
  Run, click, drive, visually verify, screenshot, and test the PatchBay desktop app
  (Rust + Rune) and CLI safely inside an isolated sandbox HOME. Activate whenever
  building or changing PatchBay UI/worker/CLI features, reproducing UI bugs,
  capturing PR screenshots, checking macOS titlebar clearance, or verifying end-to-end
  flows against patchbay-app.
---

# PatchBay App Usage & Testing Guide

PatchBay (`patchbay-app`) is a native desktop application built on **Rune**. You do **not** need `osascript`, GUI automation hacks, or source-diving into `~/.cargo/git/checkouts/rune-*` to use or test it—Rune compiles full headless scripting, element-tree inspection, screenshot capture, macOS chrome overlap checking, and a live JSON-RPC inspector socket directly into the debug binary.

---

## 5 Golden Rules (Avoid Every Known Trap)

1. **NEVER override `HOME` on `cargo run` or `cargo build`.**
   Setting `HOME="$TMP_HOME" cargo run ...` wipes Cargo's `$HOME/.cargo` cache and causes Cargo to hang re-cloning `anomalyco/rune` from GitHub.
   - **Always** compile first with your normal environment: `cargo build -p patchbay-app -p patchbay-cli`
   - **Then** run the compiled binary directly: `HOME="$SANDBOX" ./target/debug/patchbay-app ...`
2. **NEVER touch the developer's real `$HOME`.**
   Always create an isolated sandbox via `scripts/seed_sandbox.sh` (and clean it up with `trap 'rm -rf "$SANDBOX"' EXIT`). For the CLI, prefer `--home "$SANDBOX"` over overriding `HOME`.
3. **ALWAYS pass `--realtime` (with `--at`) when running `patchbay-app` headlessly.**
   PatchBay runs disk scanning and sync on a background worker thread (`rune::task::serve`). Without `--realtime`, Rune advances a virtual clock without giving the worker wall-clock time to deliver its initial `AppSnapshot`, leaving views stuck in loading/empty state.
4. **NEVER guess flag names or swallow build/run exit codes.**
   - `--snap` takes the **output PNG path**, NOT a scene name! Scene selection is `--scene <NAME>`.
     - Wrong: `--snap review out.png` (creates a stray file named `review` in CWD!)
     - Right: `--scene review --snap /tmp/review.png --realtime --at 0.5`
   - `patchbay sync` has **no `--yes` flag** (it applies immediately; use `--dry-run` to preview, `--adopt` for unmanaged targets, `--force` for drifted targets).
   - Never pipe `cargo run` / `patchbay-app` through `| tail` without `set -o pipefail`, or compile/runtime failures will look like `ENOENT` when reading output files.
5. **NEVER put `/` inside a Rune `.key(...)`.**
   Rune interprets `/` as a hierarchical key-path separator. Any dynamic key derived from a path must sanitize `/` (see `row_key()` in `crates/patchbay-app/src/snapshot/review.rs`).

---

## 1. Build & Seed an Isolated Sandbox

Build both binaries first (normal `$HOME`):

```sh
cargo build -p patchbay-app -p patchbay-cli
```

Seed a realistic temporary `$HOME` (with Antigravity, OpenCode, Kiro, canonical skills & prompts, unmanaged/diverged/broken skills, and a preserved external Kiro steering file):

```sh
# Basic sandbox (unapplied canonical items + unmanaged skills):
SANDBOX=$(.agents/skills/patchbay-app-testing/scripts/seed_sandbox.sh)

# Rich sandbox (runs initial sync for a real backup snapshot, then adds pending diffs + a conflict):
SANDBOX=$(.agents/skills/patchbay-app-testing/scripts/seed_sandbox.sh --with-backup)
```

> If writing `catalog.toml` by hand in a custom fixture, every `[prompts.<slug>]` table **must** include `order = <u32>` (e.g., `order = 10`) alongside `enabled = [...]`, and the file must begin with `schema_version = 1`.

---

## 2. Click & Drive the App Headlessly (`--script` + `--tree` + `--snap`)

Use `--script FILE.json` to **actually click buttons, toggle pills, type into inputs, scroll lists, and verify real UI + disk behavior** without opening a window.

### End-to-End Interactive Example

```sh
set -euo pipefail
cargo build -p patchbay-app -p patchbay-cli
SANDBOX=$(.agents/skills/patchbay-app-testing/scripts/seed_sandbox.sh --with-backup)
trap 'rm -rf "$SANDBOX" /tmp/pb-flow.json /tmp/pb-tree.json /tmp/pb-final.png' EXIT

cat > /tmp/pb-flow.json <<'EOF'
[
  {"t": 0.3, "type": "click", "key": "skill-toggle-rust-testing-kiro", "wait_s": 3.0},
  {"t": 0.6, "type": "click", "key": "nav-prompts", "wait_s": 2.0},
  {"t": 0.9, "type": "click", "key": "prompt-tab-preview", "wait_s": 2.0},
  {"t": 1.2, "type": "click", "key": "nav-review", "wait_s": 2.0},
  {"t": 1.5, "type": "click", "key": "apply-sync", "wait_s": 2.0}
]
EOF

HOME="$SANDBOX" ./target/debug/patchbay-app \
  --script /tmp/pb-flow.json \
  --realtime \
  --at 2.2 \
  --size 1100x680 \
  --scale 2 \
  --theme dark \
  --chrome \
  --tree /tmp/pb-tree.json \
  --snap /tmp/pb-final.png
```

Inspect the resulting UI tree and verify both UI state and disk effects:

```sh
python3 -c '
import json
els = json.load(open("/tmp/pb-tree.json"))["elements"]
for e in els:
    if e.get("key"):
        print(e["key"], "|", e.get("text") or e.get("label") or "")
'
```

### Supported `--script` JSON Event Objects

| Action | JSON Object | Notes |
|---|---|---|
| **Click by key** | `{"t": 0.5, "type": "click", "key": "nav-review", "wait_s": 2.0}` | `wait_s` pauses clock until `key` mounts (great after async worker scans!). |
| **Double click** | `{"t": 0.5, "type": "double-click", "key": "prompt-body-input"}` | Also supports `"triple-click"`, `"secondary-click"`. |
| **Type text** | `{"t": 0.8, "type": "type", "text": "rust"}` | Click the text input key first (`skills-search`, `prompt-slug-input`, `prompt-body-input`). |
| **Press key** | `{"t": 1.1, "type": "key", "name": "Enter"}` | Logical key names: `"Enter"`, `"Escape"`, `"Tab"`, `"Backspace"`, `"ArrowDown"`, etc. |
| **Paste text** | `{"t": 1.0, "paste": "# Heading\nBody"}` | Faster than `"type"` for long Markdown bodies. |
| **Scroll** | `{"t": 1.2, "type": "scroll", "key": "skills-view", "dy": -300}` | Smooth eased swipe; use `"wheel"` for single delta. |
| **Drag** | `{"t": 1.0, "type": "drag", "key": "a", "to": "b", "dur": 0.3}` | Or `"dx"` / `"dy"` instead of `"to"`. |
| **Mark time** | `{"t": 1.5, "type": "mark", "name": "after-sync"}` | Enables `--at mark:after-sync+0.2`. |
| **Resize window** | `{"t": 0.4, "type": "resize", "dw": 200, "dh": 100, "dur": 0.2}` | Useful for responsive layout checks. |

### Useful Extra Headless Flags

- `--chrome` — overlays macOS traffic-light buttons and prints `traffic lights at [...], N overlapping elements`. Always use when checking top-bar / layout changes!
- `--tree OUT.json` / `--tree-at 0.5,1.5` — dumps full element tree(s) with keys, rects, text, labels, and visibility.
- `--strip OUT.png --frames 12 --every 5` — renders a multi-frame contact sheet PNG.
- `--video OUT.mp4 --duration auto --pointer` — records an interactive demo video (requires `ffmpeg`).
- `--crop KEY` — crops `--snap` output to a single element key.

---

## 3. Capture Static Scene Snapshots (PR Evidence & Visual Audits)

List all scenes registered in `crates/patchbay-app/src/main.rs`:

```sh
./target/debug/patchbay-app --list-scenes
# skills
# prompts
# prompts-preview
# prompts-kiro
# review
# review-backups
```

Render any scene offscreen against your sandbox:

```sh
HOME="$SANDBOX" ./target/debug/patchbay-app \
  --scene review \
  --snap /tmp/review.png \
  --size 1100x680 \
  --scale 2 \
  --theme dark \
  --realtime \
  --at 0.6 \
  --chrome
```

> Always open/read the captured PNG afterward to visually inspect alignment, contrast, truncation, and traffic-light clearance.
> When adding a new scene in `crates/patchbay-app/src/main.rs`, annotate the closure parameter explicitly (`|s: &mut State| ...`) to avoid Rust `E0282`.

---

## 4. Drive a Live Window Interactively (`--inspect-socket`)

When you need step-by-step interactive debugging (inspect tree -> decide next click -> inspect again -> snap) in a real macOS window:

```sh
SOCK="/tmp/patchbay-inspect-$$.sock"
HOME="$SANDBOX" ./target/debug/patchbay-app --inspect-socket "$SOCK" &
APP_PID=$!
trap 'kill "$APP_PID" 2>/dev/null || true; rm -f "$SOCK"; rm -rf "$SANDBOX"' EXIT

# Wait for the socket to appear, then drive it via scripts/inspect_rpc.py:
RPC=".agents/skills/patchbay-app-testing/scripts/inspect_rpc.py"
for _ in $(seq 1 40); do [[ -S "$SOCK" ]] && break; sleep 0.1; done

"$RPC" "$SOCK" hello
"$RPC" "$SOCK" wait --key skills-view --timeout 5
"$RPC" "$SOCK" tree --keys-only
"$RPC" "$SOCK" click nav-review
"$RPC" "$SOCK" wait --key review-view --timeout 5
"$RPC" "$SOCK" snap /tmp/live-review.png
```

Supported `inspect_rpc.py` subcommands: `hello`, `windows`, `tree [--keys-only]`, `wait [--key K] [--text T] [--idle] [--frame N]`, `click <KEY>`, `type <TEXT>`, `key <NAME>`, `input <EVENTS_JSON>`, `snap <OUT.png>`.

---

## 5. Interactive Element Key Reference

All interactive controls in `crates/patchbay-app/src/ui/` carry stable `.key(...)` identifiers. If a key is missing, dump `--tree /tmp/tree.json` to inspect live keys.

### Shell & Navigation (`ui/mod.rs`)
- Sidebar views: `nav-skills`, `nav-prompts`, `nav-review`
- Header CTA: `goto-review`
- Status/Chrome: `topbar`, `topbar-brand`, `scope-pill`, `worker-status`, `worker-label`, `notice`, `store-path`, `detected-agents`, `agent-row-<agent>`, `agent-meta-<agent>` (`<agent>` = `antigravity` | `opencode` | `kiro`)

### Skills View (`ui/skills.rs`)
- Toolbar: `rescan`, `skills-search`, `filter-agent-<agent>`, `filter-status-all`, `filter-status-canonical`, `filter-status-unmanaged`, `filter-status-issues`, `import-all`
- Canonical cards: `skill-<slug>` (toggle expand), `skill-toggle-<slug>-<agent>`, `skill-card-<slug>`, `skill-detail-<slug>`
- Unmanaged cards: `unmanaged-<slug>` (toggle expand), `import-<slug>` (one-click import), `choose-copy-<slug>` (diverged picker), `import-candidate-<slug>-<i>` (0-indexed copy import)

### System Prompts Workbench (`ui/prompts/`)
- Stack & actions: `prompt-new`, `prompt-select-<slug>`, `prompt-up-<slug>`, `prompt-down-<slug>`, `prompt-toggle-<slug>-<agent>`, `gemini-budget-pill`
- Detail tabs: `prompt-tab-editor`, `prompt-tab-preview`
- Editor (`ui/prompts/editor.rs`): `prompt-slug-input` (new draft), `prompt-body-input`, `prompt-save`, `prompt-revert`, `prompt-delete` (click once to arm `"Confirm delete"`, click again to confirm)
- Preview (`ui/prompts/preview.rs`): `preview-agent-antigravity`, `preview-agent-opencode`, `preview-agent-kiro`, `gemini-budget-label`, `gemini-over-cap`, `preview-kiro-file-<slug>`, `preview-kiro-unmanaged-<filename>`

### Review & Sync Workbench (`ui/review/`)
- Header actions: `review-rescan`, `apply-sync`, `rollback-last` -> arms `rollback-last-confirm` & `rollback-last-cancel`
- Sub-tabs & filters: `review-tab-changes`, `review-tab-backups`, `review-filter-all`, `review-filter-<agent>`, `in-sync-view-backups`
- Ops & conflicts (`<row_key>` = `<agent>:<tilde_path_with_underscores>`, no `/`):
  - Select row: `op-<row_key>`, `conflict-<row_key>`
  - Adopt unmanaged conflict: `adopt-<row_key>`
- Backups (`ui/review/backups.rs`): `backup-restore-<snapshot_id>` -> arms `backup-confirm-<snapshot_id>` & `backup-cancel-<snapshot_id>`

---

## 6. Headless Rust UI Tests (`rune::Runtime`)

Every new UI flow should also have a deterministic Rust test in `crates/patchbay-app/src/tests/`:

- **Pure UI / layout / state tests** (no filesystem, instant):
  Use `fixture_runtime()` from `tests/fixtures.rs`. Commands are captured in `rt.state.outbox()`.
- **Full UI + background worker + real disk tests**:
  Use `let (_dir, ctx) = fixture_home(); let mut rt = worker_runtime(&ctx);` from `tests/mod.rs`.
  After clicking a button that triggers worker I/O, call `settle(&mut rt)` so `poll` drains `WorkerEvent::Finished` and Rune settles layout/animations.
- Helpers in `tests/mod.rs`: `exists(&rt, key)`, `label_of(&rt, key)`, `target_of(&rt, key)`, `rt.click(key)`, `rt.find(key)`, `rt.elements()`.

Run targeted app tests:

```sh
cargo test -p patchbay-app
```

---

## 7. CLI Testing (`patchbay-cli`)

Always pass `--home "$SANDBOX"` (never rely on real `$HOME`):

```sh
CLI=./target/debug/patchbay
"$CLI" --home "$SANDBOX" discover
"$CLI" --home "$SANDBOX" status
"$CLI" --home "$SANDBOX" import --dry-run
"$CLI" --home "$SANDBOX" import
"$CLI" --home "$SANDBOX" diff
"$CLI" --home "$SANDBOX" sync --dry-run
"$CLI" --home "$SANDBOX" sync                     # no --yes flag!
"$CLI" --home "$SANDBOX" sync --adopt --force     # adopt unmanaged & overwrite drift
"$CLI" --home "$SANDBOX" rollback --list
"$CLI" --home "$SANDBOX" rollback                 # restores newest snapshot
```

---

## 8. Pre-PR Verification Checklist

Run all checks before committing or opening a PR:

```sh
cargo fmt --all -- --check
cargo test --workspace
cargo run -p patchbay-lint
cargo clippy --workspace --all-targets -- -D warnings
.agents/skills/patchbay-feature-map-sync/scripts/check_drift.py --changed
```

If `check_drift.py` reports any drift—or if you added features, modules, Rune keys/scenes, worker commands, CLI flags, or agents—update `.agents/feature-map.md` and this skill following `.agents/skills/patchbay-feature-map-sync/SKILL.md`.

For UI changes, also run a headless `--script` or `--scene` capture with `--realtime --chrome` and inspect the PNG to verify layout and `0 overlapping elements`.

---

## Troubleshooting

| Symptom | Root Cause | Fix |
|---|---|---|
| `Updating git repository https://github.com/anomalyco/rune` hangs | Ran `HOME="$SANDBOX" cargo run ...` | Run `cargo build -p patchbay-app` first, then `HOME="$SANDBOX" ./target/debug/patchbay-app ...` |
| Screenshot is blank / says `"Scanning…"` / missing seeded items | Forgot `--realtime` (or `--at` too small) | Add `--realtime --at 0.6` (or use `"wait_s": 3.0` in `--script`) |
| `ENOENT` reading PNG + mystery file named `skills`/`review` in repo | Passed `--snap review out.png` instead of `--scene review --snap out.png` | Always separate `--scene <name>` and `--snap <path.png>` |
| `script: no element with key "..."` | Key typo, wrong view/tab, element not yet loaded, or key contains `/` | Dump `--tree /tmp/tree.json`, check Section 5 key list, add `"wait_s": 2.0`, ensure keys never contain `/` |
| `TOML parse error: missing field order` | Hand-wrote `[prompts.<slug>]` in `catalog.toml` without `order` | Use `scripts/seed_sandbox.sh` or add `order = 10` |
| `unexpected argument '--yes'` | Passed `--yes` to `patchbay sync` | Remove `--yes`; `patchbay sync` applies directly |
| `patchbay-lint` fails on new struct | Coupled `bool`s, `Option<String>` state, `confirm_*`, or split `inflight`/`activity` | Model the lifecycle/mode as an explicit Rust `enum` (see `.agents/feature-map.md` §9) |
