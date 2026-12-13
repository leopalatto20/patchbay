# App shell and navigation

The window shows a top bar with the PatchBay brand, a scope pill, and the worker status (`Idle`, `Scanning…`, `Applying…`, …). A sidebar switches between Skills, System Prompts, and Review & Sync and lists the detected agents with their counts. A status bar shows the store path and the latest notice. On macOS the top bar sits under the traffic-light buttons without overlapping them.

## Sub-features

- `shell.nav`: the sidebar switches views, and the selected tab is marked.
- `shell.worker-status`: the top-bar label reflects the worker and settles on `Idle`.
- `shell.agents`: the sidebar lists Antigravity, OpenCode, and Kiro with item counts.
- `shell.chrome`: no element overlaps the macOS traffic lights.
- `shell.goto-review`: the header CTA `Review & Sync (N)` jumps to Review.

## How to get to it (user POV)

- Launch the app; the Skills view opens by default.
- Click a sidebar item: Skills, System Prompts, or Review & Sync.
- Click the header CTA `Review & Sync (N)` or `Synced ✓` from the Skills or Prompts view.

## Driving it with pbverify

Preconditions: default seed.

- Open each view: run `drive --scene skills`, then `prompts`, then `review` with `--expect skills-view`, `--expect prompts-view`, or `--expect review-view`. The output shows `nav-<view> | tab | … | selected`.
- Worker settled: run `--scene skills --expect-text worker-label=Idle`.
- Agents listed: run `--scene skills --expect agent-row-antigravity --expect agent-row-opencode --expect agent-row-kiro`.
- Header CTA: run the script `[{"t":0.3,"type":"click","key":"goto-review","wait_s":3.0}]` with `--expect review-view`. On the default seed the label reads `Review & Sync (N)` with N > 0.
- Chrome: every drive prints `traffic-light overlap: 0` and fails otherwise. Look at the PNG top-left for clearance.

## Gotchas

- Without `--realtime` (which `pbverify.py` always adds) the worker never delivers its first snapshot and views stay empty.
- Overlap is only measured with `--chrome`. Raw `patchbay-app` runs without it prove nothing about titlebar clearance.
