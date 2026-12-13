# patchbay-core

- **Model `Scope` up front:** Keep `Scope::Global` and `Scope::Project(PathBuf)` in core APIs even while the UI only exposes `Global`.
- **Safe writes:** File mutations must be atomic (write temp file in target directory, then rename) and backed up before overwriting existing user files.
- **Deterministic output:** Rendered prompt files, sync plans, and diffs must be deterministically ordered so repeated plans produce zero spurious diffs.
