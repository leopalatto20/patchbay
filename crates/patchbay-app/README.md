# patchbay-app

Native desktop application for PatchBay built with [Rune](https://github.com/anomalyco/rune).

## Role

`patchbay-app` provides the interactive GUI for managing Skills, Global System Prompts, and Diff/Sync workflows across Antigravity, OpenCode, and Kiro.

- **Pure view layer:** Renders immutable UI state with Rune (`El`, `tok::theme`, `rune-kit` components).
- **Off-UI-thread I/O:** Runs filesystem discovery, diffing, and sync operations on a background worker so Rune's single-threaded frame loop stays responsive.
- **Headless verification:** Includes `rune::Runtime` tests to verify interactions and layout without opening a window.

## Usage

```sh
# Launch the desktop window
cargo run -p patchbay-app

# Run headless Rune UI tests
cargo test -p patchbay-app
```
