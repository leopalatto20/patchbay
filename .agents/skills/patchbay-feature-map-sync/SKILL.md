---
name: patchbay-feature-map-sync
description: >-
  Keep PatchBay's codebase feature map (.agents/feature-map.md), testing skill
  (.agents/skills/patchbay-app-testing/SKILL.md and sandbox scripts), and crate
  AGENTS.md module maps synchronized with code changes. Activate whenever adding
  new features, creating/moving/deleting Rust modules, adding or renaming Rune UI
  keys or debug scenes, changing worker Commands, CLI commands/flags, target
  coding agents, store schemas, or patchbay-lint rules—and before committing or
  opening a PR.
---

# PatchBay Feature Map & Testing Skill Sync

`.agents/feature-map.md` is PatchBay's failure-first navigation map, and `.agents/skills/patchbay-app-testing/SKILL.md` is the live playbook for driving and testing the app. Both lose value immediately if paths, symbols, Rune keys, scenes, or CLI flags drift behind the code.

Use this skill to update them **as part of the same task/PR** whenever you change code or build new features.

---

## Owned Documentation (In Priority Order)

1. **Primary — `.agents/feature-map.md`**
   - System architecture & crate data flow diagram
   - `Quick Triage: Symptom → Where to Go` table
   - `Feature-by-Feature Map` (files, load-bearing symbols, tests)
   - `Cross-Cutting Change Checklists`
2. **Secondary — `.agents/skills/patchbay-app-testing/`**
   - `SKILL.md`: Golden Rules, Rune scenes (§3), Interactive Element Key Reference (§5), CLI commands/flags (§7), Troubleshooting table
   - `scripts/seed_sandbox.sh`: realistic sandbox fixtures when new agents, schemas, or UI states are introduced
   - `scripts/inspect_rpc.py`: only if Rune's `--inspect-socket` RPC protocol changes
3. **Tertiary — `AGENTS.md` & `crates/*/AGENTS.md`**
   - Update crate `## Module Map` sections when adding, renaming, splitting, or removing source files
   - Update root `AGENTS.md` only when adding a new crate, supported agent, top-level scope, or global invariant

---

## When to Update vs. When to Skip

### Update Trigger Matrix

| Code change you made | `.agents/feature-map.md` | `.agents/skills/patchbay-app-testing/` | `AGENTS.md` |
|---|---|---|---|
| **Added / renamed / split / deleted a `.rs` file** | Add/update/remove path in the matching Feature section (or add a new Feature section for a major new domain) | Update any file path references if affected | Update `## Module Map` in `crates/<crate>/AGENTS.md` |
| **Added a new UI view, screen, or major feature** | Add a new numbered Feature section, update Quick Triage with its main failure modes, update System Architecture if data flow changed | Add interactive `.key(...)` entries to §5, add any new Rune scene to §3, extend `scripts/seed_sandbox.sh` if the view needs seeded state | Update `crates/patchbay-app/AGENTS.md` |
| **Added / renamed / removed Rune `.key(...)` controls** | Update key mentions in the Feature section if load-bearing | **Required:** update §5 (`Interactive Element Key Reference`) | — |
| **Added / renamed / removed a Rune scene in `main.rs`** | Update scene list in §1 (`App Shell, Window Chrome, Navigation & Scenes`) | **Required:** update `--list-scenes` list in §3 (`Static Scene Snapshots`) | — |
| **Added / changed a worker `Command` or `Activity`** | Update `Worker Execution` row in the affected Feature section and §5 (`Background Worker`) | Update `--script` example or Troubleshooting if timing/behavior changed | — |
| **Added / changed a CLI subcommand or flag** | Update §8 (`CLI`) and Quick Triage if new exit-code/flag failure modes exist | **Required:** update §7 (`CLI Testing`) and Golden Rule #4 if there is a flag gotcha | Update `crates/patchbay-cli/AGENTS.md` |
| **Added / changed a target coding agent (`AgentId`)** | Update §6 (`Agent Discovery`), §3/§4 if agent has special rendering/sync rules, and Cross-Cutting checklist | Update §5 (`<agent>` list, preview/filter keys), `scripts/seed_sandbox.sh` (dirs & fixtures) | Update root `AGENTS.md` and `crates/patchbay-adapters/AGENTS.md` |
| **Changed store schema (`config.toml`, `catalog.toml`, `scope.toml`, frontmatter)** | Update §7 (`Canonical Store`) and Quick Triage load-error row | Update §1 note, Troubleshooting, and `scripts/seed_sandbox.sh` fixtures | Update `crates/patchbay-core/AGENTS.md` |
| **Added / removed a `patchbay-lint` rule** | **Required:** update §9 (`Explicit State-Machine Linting`) | Update Troubleshooting row if needed | — |
| **Hit a new testing/runtime trap while verifying** | Add a symptom row to `Quick Triage` if it is a codebase bug class | Add a Golden Rule or Troubleshooting row if it is a test/CLI/Rune harness trap | — |

### Skip Docs Churn When…
Do **not** edit the feature map or testing skill for:
- Purely internal refactors inside an existing file that keep paths, exported/load-bearing symbols, UI keys, and failure modes unchanged
- Visual polish (colors, spacing, copy tweaks) that does not alter element keys or layout invariants
- Adding unit tests to an already-mapped test file

---

## Step-by-Step Sync Workflow

### Step 1: Run the Automated Drift Checker

Always start by running `scripts/check_drift.py` to get an exact mechanical audit + a diff-based impact report:

```sh
# For uncommitted changes in your working tree:
.agents/skills/patchbay-feature-map-sync/scripts/check_drift.py --changed

# Or for an entire feature branch compared against main:
.agents/skills/patchbay-feature-map-sync/scripts/check_drift.py --since main
```

`check_drift.py` mechanically detects:
- `[DEAD PATH]` — backticked paths in `.agents/feature-map.md`, `patchbay-app-testing/SKILL.md`, `AGENTS.md`, or `crates/*/AGENTS.md` that no longer exist on disk
- `[UNMAPPED FILE]` — `.rs` source files under `crates/` not mapped in `.agents/feature-map.md`
- `[SCENE DRIFT]` / `[STALE SCENE]` — Rune scenes in `crates/patchbay-app/src/main.rs` out of sync with docs
- `[COMMAND DRIFT]` — `worker::Command` variants missing from `.agents/feature-map.md`
- `[CLI DRIFT]` — `patchbay-cli` subcommands missing from docs
- `[AGENT DRIFT]` — `AgentId` variants missing from docs
- `[LINT RULE DRIFT]` / `[STALE LINT RULE]` — `patchbay-lint` rules out of sync with `.agents/feature-map.md` §9
- `[UI KEY DRIFT]` / `[STALE UI KEY]` — interactive Rune UI keys (`button`, `agent_toggle`, `segment_tab`, `nav_item`) out of sync with `patchbay-app-testing/SKILL.md` §5

### Step 2: Update `.agents/feature-map.md`

Review both the `[...]` findings and the `Doc Sync Impact Report` sections from Step 1, then update `.agents/feature-map.md` following these rules:

1. **Feature-by-Feature Map**:
   - Use exact workspace-relative backticked paths (e.g., `` `crates/patchbay-app/src/ui/skills.rs` ``) so `check_drift.py` continues to validate them.
   - List **load-bearing symbols** only: public/module-level structs, enums, traits, `Command` variants, primary view/state entrypoints, and key constants.
   - **Never include line numbers** — line numbers rot on the next edit.
   - When adding a major new capability (e.g., MCP servers, project-scoped workspaces, settings view), add a dedicated numbered section (`### 10. ...`) rather than cramming unrelated layers into an existing table.
   - Delete removed files and symbols immediately; never leave deprecated ghosts behind.
2. **Quick Triage (`Symptom → Where to Go`)**:
   - Write symptoms from the perspective of what fails visibly (error banner, stuck state, wrong diff, wrong file on disk, lint failure), not abstract architecture names.
   - Keep each row to 2–4 concrete starting files/symbols.
3. **System Architecture & Cross-Cutting Checklists**:
   - Update the Mermaid diagram only when crate dependencies, threads, or major data flows change.
   - Update `Cross-Cutting Change Checklists` if adding a new action/agent/scene now requires an extra touchpoint (e.g., a new fixed-size per-agent array or registration table).

### Step 3: Update `.agents/skills/patchbay-app-testing/`

1. **Interactive Element Key Reference (`SKILL.md` §5)**:
   - Add every new interactive `.key(...)` (buttons, toggles, tabs, text inputs, clickable rows, confirmation controls).
   - Use `<placeholder>` notation matching the actual format string (e.g., `skill-toggle-<slug>-<agent>`, `backup-confirm-<snapshot_id>`).
   - Verify no new key embeds `/` (Rune treats `/` as a hierarchical separator).
2. **Static Scenes (`SKILL.md` §3)**:
   - Keep the `# <scene>` list in §3 identical to `./target/debug/patchbay-app --list-scenes`.
3. **CLI Testing (`SKILL.md` §7)**:
   - Document any new subcommands or non-obvious flags (especially destructive vs. dry-run flags).
4. **Sandbox Fixtures (`scripts/seed_sandbox.sh`)**:
   - If a new feature, target agent, or schema requirement cannot be exercised with the existing sandbox, extend `seed_sandbox.sh` so future agents can visually verify it immediately without hand-crafting TOML.
   - If you change `seed_sandbox.sh`, test both default and `--with-backup` modes against the compiled CLI!
5. **Golden Rules & Troubleshooting**:
   - Only add a new Golden Rule or Troubleshooting row for a genuinely recurring trap (e.g., silent failure, surprising flag, timing hazard). Keep the list tight and high-signal.

### Step 4: Sync `AGENTS.md` Module Maps (If Files Changed)

If you created, renamed, or deleted `.rs` files inside a crate, update that crate's `## Module Map` in `crates/<crate>/AGENTS.md` to match.

### Step 5: Verify Zero Drift

Re-run the drift checker and confirm it exits `0`:

```sh
.agents/skills/patchbay-feature-map-sync/scripts/check_drift.py
```

If you updated `scripts/seed_sandbox.sh` or Rune scenes/keys in `patchbay-app-testing/SKILL.md`, also smoke-test them against the compiled binary:

```sh
cargo build -p patchbay-app -p patchbay-cli
./target/debug/patchbay-app --list-scenes
SANDBOX=$(.agents/skills/patchbay-app-testing/scripts/seed_sandbox.sh --with-backup)
./target/debug/patchbay --home "$SANDBOX" status
rm -rf "$SANDBOX"
```

---

## Keeping `check_drift.py` Accurate

If PatchBay introduces a new crate, a new interactive widget helper (like `button`/`agent_toggle`/`segment_tab`), or a new top-level `SKILL.md` section that should be audited automatically, update `.agents/skills/patchbay-feature-map-sync/scripts/check_drift.py` in the same PR so the automated guardrail evolves with the codebase.
