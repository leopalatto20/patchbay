# patchbay-app — Agent Guide

## Role

Native Rune desktop frontend for PatchBay: UI state, views, interactions, and the background worker bridging `patchbay-core` and `patchbay-adapters`.

## Rules

- **No domain logic in views:** Never implement filesystem parsing, diff generation, or sync logic inside Rune `view` functions or event callbacks; delegate to `patchbay-core` and `patchbay-adapters`.
- **Keep the UI thread non-blocking:** Rune runs a single-threaded frame pipeline (`RuntimeCore`); run all disk I/O, discovery, and sync execution off the UI thread and pass immutable snapshots back to UI state.
- **Forbid `unsafe`:** Keep `#![forbid(unsafe_code)]` at the crate root.
- **Stable keys and accessibility:** Assign explicit `.key(...)`, `.role(...)`, and `.label(...)` to interactive elements so both screen readers and headless `rune::Runtime` tests can target them reliably.
- **Headless UI tests required:** Every new interactive flow or view should include a `rune::Runtime` unit test using fixture state (never reading `$HOME`).
- Cut taglines, helper text and secondary labels. If a screen needs them to make sense, fix the layout.
