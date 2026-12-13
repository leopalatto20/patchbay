---
name: verify-patchbay
description: >-
  Drive the PatchBay desktop app (Rust + Rune) and the `patchbay` CLI the way a user does,
  inside a disposable sandbox HOME, and capture proof (PNG, element tree, CLI transcript,
  file diffs). Use when building or changing PatchBay UI, worker, sync, or CLI behavior,
  reproducing a bug, or collecting PR evidence.
---

# Verify PatchBay

PatchBay has two user surfaces: the desktop app `patchbay-app` (primary) and the CLI `patchbay`. Rune compiles a headless driver into the debug app binary: `--script` clicks and types by element key, `--tree` dumps the element and accessibility tree, `--snap` saves a PNG, and `--chrome` reports overlap with the macOS traffic lights. You never need `osascript` or the Rune sources.

All commands run from the repo root. `V=.agents/skills/verify-patchbay/scripts`.

## Launch

1. Build once with your normal environment. **Never set `HOME` on `cargo`**, because Cargo then re-clones `anomalyco/rune` and hangs.
   ```sh
   cargo build -p patchbay-app -p patchbay-cli
   ```
2. Seed a disposable HOME. Use the exact path it prints, `/tmp/patchbay-sandbox-*`, and never resolve it to `/private/tmp/...`. The sync manifest stores absolute paths, so a different spelling turns every managed target into a conflict.
   ```sh
   SANDBOX=$($V/seed_sandbox.sh)                # canonical items not yet applied, plus unmanaged skills
   SANDBOX=$($V/seed_sandbox.sh --with-backup)  # one real sync and backup, then pending edits and 1 Kiro conflict
   RUN=/tmp/patchbay-verify/$(date +%Y%m%d-%H%M%S)   # evidence dir; survives cleanup
   ```
   Seed contents are listed in [features/README.md](features/README.md).

Each headless app run is short-lived. It starts, plays the script, captures, and exits, so there is no server to keep alive. Every drive is its own process against the same sandbox, and state carries over through the files on disk.

## Doctor

Run this first, and again after any surprising result. It is read-only for the sandbox.

```sh
$V/pbverify.py doctor "$SANDBOX"
```

The doctor checks four things:
- both binaries exist and are newer than every `crates/**/*.rs`, `Cargo.toml`, and `Cargo.lock`;
- the path is a seed sandbox and not your real `$HOME`;
- `patchbay status` reports an initialized store;
- the app reaches the Skills view with `worker-label` = `Idle` and 0 traffic-light overlaps.

It prints `DOCTOR OK` or `FAIL: <reason>` with the fix.

## Drive

### Desktop app (headless)

Write a Rune script and run it with `pbverify.py drive`. The helper always adds `--realtime --chrome --size 1100x680 --scale 2 --theme dark --tree --snap`. It runs from a scratch cwd, defaults `--at` to the last event's `t` plus 0.8, and prints the run's interactive keys with their a11y states.

```sh
cat > "$RUN/flow.json" <<'EOF'
[
  {"t": 0.3, "type": "click", "key": "nav-review", "wait_s": 3.0},
  {"t": 0.6, "type": "click", "key": "adopt-kiro:~_.kiro_steering_patchbay-security.md", "wait_s": 3.0},
  {"t": 1.6, "type": "click", "key": "apply-sync", "wait_s": 3.0}
]
EOF
$V/pbverify.py drive --sandbox "$SANDBOX" --out "$RUN" --name apply --script "$RUN/flow.json" \
  --expect review-in-sync --expect-text notice="Applied" --prefix apply
```

Static screen: `--scene <name>` instead of `--script`. Scene names come from `./target/debug/patchbay-app --list-scenes`.

Assertions make the exit code non-zero and add an `ERROR:` line:

| Flag | Fails when |
|---|---|
| `--expect KEY` | `KEY` is not mounted |
| `--absent KEY` | `KEY` is mounted |
| `--expect-text KEY=TEXT` | the key's text or label does not contain `TEXT` |
| `--expect-state KEY=STATE` | the key's a11y states do not include `STATE` (`checked`, `unchecked`, `selected`, `disabled`, `expanded`, `collapsed`) |
| (always) | the app exits non-zero, or any element overlaps the traffic lights |

Script events (`t` is virtual seconds; `wait_s` pauses the clock until the key mounts, so use it after anything the worker does):

| Event | JSON |
|---|---|
| Click | `{"t": 0.3, "type": "click", "key": "nav-prompts", "wait_s": 3.0}` |
| Type into the focused input | `{"t": 0.8, "type": "type", "text": "rust", "every": 0.01}` |
| Paste (long text) | `{"t": 1.0, "paste": "# Heading\nBody"}` |
| Key press | `{"t": 1.1, "type": "key", "name": "Enter"}` (`Escape`, `Tab`, `Backspace`, `ArrowDown`) |
| Scroll a container | `{"t": 1.0, "type": "scroll", "key": "view-content", "dy": -400}` |
| Double, triple, or secondary click | `"type": "double-click"`, `"triple-click"`, `"secondary-click"` |

Finding keys: every drive prints the interactive keys. To list any saved tree, run `$V/pbverify.py keys "$RUN/<name>.tree.json" --prefix <p>`. Each feature file lists its stable handles.

### CLI

`pbverify.py cli` always injects `--home "$SANDBOX"` and records the command, stdout, stderr, and exit code:

```sh
$V/pbverify.py cli --sandbox "$SANDBOX" --out "$RUN" --name status -- status
```

### Live window (optional, interactive debugging)

```sh
SOCK="/tmp/patchbay-inspect-$$.sock"
HOME="$SANDBOX" ./target/debug/patchbay-app --inspect-socket "$SOCK" & APP_PID=$!
for _ in $(seq 1 40); do [[ -S "$SOCK" ]] && break; sleep 0.1; done
$V/inspect_rpc.py "$SOCK" wait --key skills-view --timeout 5
$V/inspect_rpc.py "$SOCK" click nav-review
$V/inspect_rpc.py "$SOCK" tree --keys-only
$V/inspect_rpc.py "$SOCK" snap "$RUN/live.png"
```

`inspect_rpc.py` subcommands: `hello`, `windows`, `tree [--keys-only]`, `wait [--key K] [--text T] [--idle] [--frame N] [--timeout S]`, `click KEY`, `type TEXT`, `key NAME`, `input EVENTS_JSON`, `snap OUT.png`. This path opens a real window on the desktop. Prefer headless drives unless you need to decide each step from the previous one.

## Evidence

Each proof lives in `$RUN` (`/tmp/patchbay-verify/<timestamp>/`):

- `<name>.png`, `<name>.tree.json`, `<name>.log` (exact command plus Rune output), and `<name>.summary.txt` for app drives;
- `<name>.cli.txt` for CLI runs;
- before and after file listings for side effects:
  ```sh
  $V/pbverify.py files "$SANDBOX" > "$RUN/before.txt"   # ~/path [sha256-10] or ~/path -> symlink target
  # ... drive ...
  $V/pbverify.py files "$SANDBOX" > "$RUN/after.txt"; diff "$RUN/before.txt" "$RUN/after.txt"
  ```

Proof standards:
- **Drive the real user path.** Click the control in the view; do not call state setters or test hooks.
- **Capture the action and the resulting state.** The drive's key and state lines plus the PNG cover the UI. Then prove the side effect on disk with a `files` diff, the file contents, or a read-only CLI view such as `patchbay status`, `diff`, or `rollback --list`.
- **Look at every PNG you cite.** Check alignment, truncation, and titlebar clearance.
- **Do not trust names for "safe" modes.** `--dry-run` and `diff` claim not to write. Prove it with a `files` diff before and after.

## Cleanup

```sh
rm -rf "$SANDBOX"                       # the sandbox only; $RUN evidence stays
kill "$APP_PID" 2>/dev/null || true; rm -f "$SOCK"   # only if you started a live window
```

Kill only the PID you started, never by process name. Headless drives exit on their own. Clean up after failed iterations too.

## Helpers

All helpers are executable, use no dependencies, and live in `scripts/`:

- `seed_sandbox.sh [--with-backup] [--cli PATH]` prints a new sandbox path. `--with-backup` needs the built CLI.
- `pbverify.py doctor|drive|cli|files|keys`, described above. `pbverify.py -h` gives the summary.
- `inspect_rpc.py SOCKET <subcommand>` is a JSON-RPC client for `--inspect-socket`.

## Feature map

[features/README.md](features/README.md) indexes one file per user-facing feature: how to reach it, how to drive it with these helpers, and what proves it works. Keep it user-facing. When the app changes, update it with the [maintain-verification-skill](../maintain-verification-skill/SKILL.md) pass, not on every refactor.

## Adjacent checks (not user-path proof)

These belong in a PR's checks but do not replace a drive:

```sh
cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace          # includes headless rune::Runtime UI tests and patchbay-lint
```
