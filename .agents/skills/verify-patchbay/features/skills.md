# Skills

The Skills view lists canonical skills from PatchBay's store and unmanaged skills found in agent directories. Users search, filter by agent or status, expand a card, and toggle a skill per agent. Each toggle is saved to the catalog and shows up as a pending change in Review. Unmanaged skills can be imported one at a time or in bulk. Diverged copies open a picker to choose which copy to import. Non-importable directories show a diagnostic and a disabled Import button.

## Sub-features

- `skills.list`: canonical cards with per-agent toggles, and an unmanaged section.
- `skills.search`: the search box narrows the cards by text.
- `skills.filter`: the agent filter pills and the status tabs All / Canonical / Unmanaged / Issues.
- `skills.toggle`: a per-agent toggle flips state and writes `catalog.toml`.
- `skills.import-one`: one-click import of an unmanaged skill.
- `skills.import-diverged`: `Choose copy`, then `Import this` on one candidate.
- `skills.import-all`: `Import (N)` imports every safe candidate.
- `skills.not-importable`: a broken directory shows a disabled Import.

## How to get to it (user POV)

- Sidebar `Skills`, which is the default view.
- Toolbar: `Rescan`, the search box, the agent filter pills, the status tabs, and `Import (N)`.
- Card header: click the name to expand it, or click an agent chip (AG / OC / Kiro) to toggle.

## Driving it with pbverify

Preconditions: default seed. Keys: `skills-search`, `filter-agent-<agent>`, `filter-status-{all,canonical,unmanaged,issues}`, `rescan`, `import-all`, `skill-card-<slug>`, `skill-toggle-<slug>-<agent>`, `unmanaged-card-<slug>`, `import-<slug>`, `choose-copy-<slug>`, `import-candidate-<slug>-<i>`.

- Toggle: snapshot `files` first, then run `[{"t":0.3,"type":"click","key":"skill-toggle-rust-testing-kiro","wait_s":3.0}]` with `--prefix skill-toggle-rust`. Result: `skill-toggle-rust-testing-kiro | … | checked`, and the `files` diff shows only `~/.config/patchbay/catalog.toml` changed, with `kiro` in `[skills.rust-testing].enabled`.
- Search: click `skills-search`, then `{"type":"type","text":"rust","every":0.01}`, then run with `--expect skill-card-rust-testing --absent skill-card-code-review`.
- Status filter: click `filter-status-unmanaged`, then run with `--absent skill-card-rust-testing --expect unmanaged-card-playwright-cli`.
- Import one and a diverged copy:
  ```json
  [
    {"t": 0.3, "type": "click", "key": "import-playwright-cli", "wait_s": 3.0},
    {"t": 0.8, "type": "click", "key": "choose-copy-git-workflow", "wait_s": 3.0},
    {"t": 1.0, "type": "scroll", "key": "view-content", "dy": -400},
    {"t": 1.6, "type": "click", "key": "import-candidate-git-workflow-1", "wait_s": 3.0}
  ]
  ```
  Run with `--expect skill-card-playwright-cli --expect skill-card-git-workflow`. Result: `~/.config/patchbay/skills/{playwright-cli,git-workflow}/SKILL.md` exist. `git-workflow/SKILL.md` contains `Kiro copy`, and `skill-toggle-git-workflow-kiro` is `checked`.
- Not importable: run `--scene skills --expect-state import-broken-helper=disabled`.

## Gotchas

- Candidate indices are 0-based. In the default seed, `-0` is the Antigravity copy and `-1` is the Kiro copy. Confirm with the `import-candidate-*` labels before you claim which copy was imported.
- The candidate picker renders below the fold at 1100x680. Clicking without scrolling `view-content` fails with `is not shown … scroll it into view first`.
- `type` sends one character every 0.035 s by default. Pass `"every": 0.01`, or leave enough time before the next event, or the remaining characters land in whatever is focused next.
- A toggle only changes the catalog. Agent directories change only after Apply Sync ([review-sync.md](review-sync.md)).
