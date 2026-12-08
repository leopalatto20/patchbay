# patchbay-cli — Agent Guide

## Role

Thin CLI shell over `patchbay-core` and `patchbay-adapters` for rapid testing, scripting, and non-interactive workflows.

## Rules

- **No business logic in the CLI:** All discovery, planning, diffing, import, and sync logic must live in `patchbay-core` or `patchbay-adapters`; `patchbay-cli` only parses arguments, invokes core/adapter APIs, and formats output.
- **Read-only by default:** Commands must never mutate disk unless explicitly invoked as a mutating command (`import`, `sync`, `rollback`) and should support a dry-run / diff preview path.
- **Zero UI dependencies:** Never depend on `rune` or `patchbay-app`.
- **Clean exit codes:** Return non-zero exit codes on errors and print actionable diagnostics to `stderr`.
