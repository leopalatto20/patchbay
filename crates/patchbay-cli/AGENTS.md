# patchbay-cli

- **Read-only by default:** Commands must never mutate disk unless explicitly invoked as a mutating command (`import`, `sync`, `rollback`) and should support a dry-run / diff preview path.
