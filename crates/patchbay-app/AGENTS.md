# patchbay-app

- **Keep the UI thread non-blocking:** Rune runs a single-threaded frame pipeline (`RuntimeCore`); run all disk I/O, discovery, and sync execution on `src/worker/` and pass immutable snapshots back to UI state.
- **Stable keys and accessibility:** Assign explicit `.key(...)`, `.role(...)`, and `.label(...)` to interactive elements so screen readers and headless `rune::Runtime` tests can target them reliably.
- **No `/` in keys:** Rune treats `/` as a key-path separator; sanitize any key derived from a path (see `row_key()` in `src/snapshot/review.rs`).
- **Scene closures:** Annotate new `AppSpec.scenes` closures as `|s: &mut State| ...` to avoid `E0282`.
- **Headless UI tests required:** Every new interactive flow or view should include a `rune::Runtime` unit test using fixture state.
- Cut taglines, helper text and secondary labels. If a screen needs them to make sense, fix the layout.
