# System prompts

The System Prompts view is a workbench of ordered prompt modules. Users create a module, edit its Markdown, save or revert, delete it with a two-step confirmation, move it up or down, and enable it per agent. The Preview tab shows exactly what each agent will receive: Antigravity `GEMINI.md` with a 24 KB budget meter, OpenCode `AGENTS.md`, and Kiro `steering/patchbay-*.md` files, with unmanaged steering files listed and left untouched.

## Sub-features

- `prompts.create`: `+ New`, then a slug and body, then `Create`. This writes `prompts/<slug>.md` and adds a catalog entry with the next order and no agents enabled.
- `prompts.edit`: edit the body, then `Save`, or `Revert` to discard.
- `prompts.delete`: `Delete` arms `Confirm delete`, and a second click removes the module.
- `prompts.reorder`: up and down arrows change the order. The arrows are disabled at the top and bottom of the list.
- `prompts.toggle`: per-agent chips enable a module for an agent.
- `prompts.preview`: per-agent rendered output, the Gemini budget, and the Kiro managed and unmanaged file lists.

## How to get to it (user POV)

- Sidebar `System Prompts`. The scenes `prompts`, `prompts-preview` (Antigravity), and `prompts-kiro` jump straight there.
- The module list on the left; the `Editor` / `Preview` tabs on the right; agent tabs inside Preview.

## Driving it with pbverify

Preconditions: default seed. Keys: `prompt-new`, `prompt-slug-input`, `prompt-body-input`, `prompt-save`, `prompt-revert`, `prompt-delete`, `prompt-select-<slug>`, `prompt-up-<slug>`, `prompt-down-<slug>`, `prompt-toggle-<slug>-<agent>`, `prompt-tab-editor`, `prompt-tab-preview`, `preview-agent-{antigravity,opencode,kiro}`, `gemini-budget`, `gemini-budget-label`, `gemini-over-cap`, `preview-<agent>-text`, `preview-kiro-file-<slug>`, `preview-kiro-unmanaged-<filename>`.

- Create:
  ```json
  [
    {"t": 0.3, "type": "click", "key": "nav-prompts", "wait_s": 3.0},
    {"t": 0.5, "type": "click", "key": "prompt-new", "wait_s": 2.0},
    {"t": 0.7, "type": "click", "key": "prompt-slug-input", "wait_s": 2.0},
    {"t": 0.8, "type": "type", "text": "verify-note", "every": 0.01},
    {"t": 1.0, "type": "click", "key": "prompt-body-input"},
    {"t": 1.1, "paste": "# Verify note\nWritten by verify-patchbay."},
    {"t": 1.3, "type": "click", "key": "prompt-save", "wait_s": 2.0}
  ]
  ```
  Run with `--expect-state prompt-select-verify-note=checked`. Result: `~/.config/patchbay/prompts/verify-note.md` holds the pasted body, and `catalog.toml` has `[prompts.verify-note]` with `order = 30` and `enabled = []`.
- Preview: click `prompt-tab-preview` and then `preview-agent-opencode`. Run with `--expect preview-opencode-text`. Then `pbverify.py keys <tree> --prefix preview-opencode-text` shows the rendered `base-rules` and `security` bodies in order.
- Kiro preservation: run `--scene prompts-kiro --expect preview-kiro-unmanaged-team-external.md`.
- Delete: select a module, click `prompt-delete`, check that its label is `Confirm delete`, click `prompt-delete` again, then run with `--absent prompt-select-<slug>`. The file is gone from `~/.config/patchbay/prompts/`.

## Gotchas

- The list label is the module's H1 or title, not its slug. `verify-note` shows as `Verify note`.
- A new module starts disabled for every agent, so it is absent from every preview until you toggle it on.
- Slow `type` input spills into the next focused field (see [skills.md](skills.md)). Paste bodies instead of typing them.
- Switching views while a delete is armed cancels the confirmation.
