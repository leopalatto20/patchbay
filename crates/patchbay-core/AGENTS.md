# patchbay-core — Agent Guide

## Role

Owns PatchBay's canonical data model, local store, `SKILL.md` / prompt parsing, sync planner, unified diffing, manifest tracking, and backup/rollback logic.

## Rules

- **Zero UI or adapter coupling:** Never add dependencies on `rune`, `patchbay-adapters`, `patchbay-cli`, or `patchbay-app`.
- **Injectable paths only:** All filesystem operations must take `&PathContext` (or explicit `&Path`), never read `HOME` directly inside library logic.
- **Model `Scope` up front:** Keep `Scope::Global` and `Scope::Project(PathBuf)` in core APIs even while the MVP UI only exposes `Global`.
- **Safe writes:** File mutations must be atomic (write temp file in target directory, then rename) and backed up before overwriting existing user files.
- **Deterministic output:** Rendered prompt files, sync plans, and diffs must be deterministically ordered so repeated plans produce zero spurious diffs.
- **Unit test everything in temp dirs:** Every planner, parser, and store behavior must have isolated unit tests using temporary directories.
