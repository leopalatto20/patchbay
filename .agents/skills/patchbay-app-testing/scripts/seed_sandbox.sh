#!/usr/bin/env bash
set -euo pipefail

# Creates an isolated temporary $HOME populated with realistic PatchBay fixtures
# (Antigravity, OpenCode, Kiro, canonical skills & prompts, unmanaged/diverged/broken skills,
# and an unmanaged Kiro steering file). Prints the sandbox path to stdout.
#
# Usage:
#   SANDBOX=$(.agents/skills/patchbay-app-testing/scripts/seed_sandbox.sh)
#   SANDBOX=$(.agents/skills/patchbay-app-testing/scripts/seed_sandbox.sh --with-backup)
#   trap 'rm -rf "$SANDBOX"' EXIT

WITH_BACKUP=0
PATCHBAY_BIN=""

while [[ $# -gt 0 ]]; do
  case "$1" in
    --with-backup)
      WITH_BACKUP=1
      shift
      ;;
    --cli)
      PATCHBAY_BIN="${2:?--cli requires a path to the patchbay binary}"
      shift 2
      ;;
    -h|--help)
      sed -n '3,12p' "$0"
      exit 0
      ;;
    *)
      echo "unknown argument: $1" >&2
      exit 2
      ;;
  esac
done

SANDBOX=$(mktemp -d /tmp/patchbay-sandbox-XXXXXX)

mkdir -p \
  "$SANDBOX/.gemini/config/skills" \
  "$SANDBOX/.config/opencode/skills" \
  "$SANDBOX/.kiro/skills" \
  "$SANDBOX/.kiro/steering" \
  "$SANDBOX/.agents/skills/playwright-cli" \
  "$SANDBOX/.config/patchbay/skills/rust-testing/references" \
  "$SANDBOX/.config/patchbay/skills/code-review" \
  "$SANDBOX/.config/patchbay/prompts"

cat > "$SANDBOX/.config/patchbay/config.toml" <<'EOF'
schema_version = 1
EOF

cat > "$SANDBOX/.config/patchbay/catalog.toml" <<'EOF'
schema_version = 1

[skills.rust-testing]
enabled = ["antigravity", "opencode"]

[skills.code-review]
enabled = ["antigravity"]

[prompts.base-rules]
order = 10
enabled = ["antigravity", "opencode", "kiro"]

[prompts.security]
order = 20
enabled = ["antigravity", "opencode"]
EOF

cat > "$SANDBOX/.config/patchbay/skills/rust-testing/SKILL.md" <<'EOF'
---
name: rust-testing
description: Temp-dir isolation, property tests, and headless Rune runtime assertions.
---
# Rust Testing Patterns

- Always inject `PathContext` instead of reading `$HOME`.
- Assert UI state headlessly with `rune::Runtime` or `--script` + `--tree`.
EOF

printf '# Supporting reference\nUse TempDir for all filesystem tests.\n' \
  > "$SANDBOX/.config/patchbay/skills/rust-testing/references/isolation.md"

cat > "$SANDBOX/.config/patchbay/skills/code-review/SKILL.md" <<'EOF'
---
name: code-review
description: Crate boundaries, non-destructive sync, and explicit state machines.
---
# Code Review Checklist

- Keep core and adapters free of Rune UI dependencies.
- Model multi-step flows as explicit Rust enums.
EOF

cat > "$SANDBOX/.config/patchbay/prompts/base-rules.md" <<'EOF'
---
title: Base Coding Rules
---
# Base Coding Rules

- Keep crate boundaries strict and minimal.
- Prefer atomic file writes with timestamped backups.
- Never touch the developer's real `$HOME` in automated tests.
EOF

cat > "$SANDBOX/.config/patchbay/prompts/security.md" <<'EOF'
---
title: Security Guardrails
---
# Security Guardrails

- Never log secrets or tokens.
- Preserve unmanaged symlinks inside target agent directories.
EOF

# Unmanaged: one-click importable shared-pool skill
cat > "$SANDBOX/.agents/skills/playwright-cli/SKILL.md" <<'EOF'
---
name: playwright-cli
description: Headless browser verification workflow.
---
# Playwright CLI

Run browser checks in isolated sessions.
EOF

# Unmanaged: diverged copies across Antigravity and Kiro
mkdir -p "$SANDBOX/.gemini/config/skills/git-workflow" "$SANDBOX/.kiro/skills/git-workflow"
cat > "$SANDBOX/.gemini/config/skills/git-workflow/SKILL.md" <<'EOF'
---
name: git-workflow
description: Branch naming and rebase guidelines.
---
# Git Workflow (Antigravity copy)
Use topic branches and squash merges.
EOF

cat > "$SANDBOX/.kiro/skills/git-workflow/SKILL.md" <<'EOF'
---
name: git-workflow
description: Branch naming and rebase guidelines.
---
# Git Workflow (Kiro copy)
Use linear history and conventional commits.
EOF

# Unmanaged: non-importable directory (missing SKILL.md)
mkdir -p "$SANDBOX/.kiro/skills/broken-helper"
printf 'not a skill directory\n' > "$SANDBOX/.kiro/skills/broken-helper/notes.txt"

# Unmanaged Kiro steering file (must always be preserved untouched)
cat > "$SANDBOX/.kiro/steering/team-external.md" <<'EOF'
# External Team Steering
Managed outside PatchBay — must never be overwritten or deleted.
EOF

if [[ "$WITH_BACKUP" -eq 1 ]]; then
  if [[ -z "$PATCHBAY_BIN" ]]; then
    REPO_ROOT=$(git rev-parse --show-toplevel 2>/dev/null || pwd)
    PATCHBAY_BIN="$REPO_ROOT/target/debug/patchbay"
  fi
  if [[ ! -x "$PATCHBAY_BIN" ]]; then
    echo "error: --with-backup requires a compiled patchbay CLI binary at $PATCHBAY_BIN (run: cargo build -p patchbay-cli)" >&2
    rm -rf "$SANDBOX"
    exit 1
  fi

  # Perform an initial sync so a real backup snapshot and managed manifest exist on disk.
  "$PATCHBAY_BIN" --home "$SANDBOX" sync >/dev/null

  # Introduce realistic pending changes (prompt update + skill enable + unmanaged collision).
  cat > "$SANDBOX/.config/patchbay/prompts/base-rules.md" <<'EOF'
---
title: Base Coding Rules
---
# Base Coding Rules

- Keep crate boundaries strict and minimal.
- Prefer atomic file writes with timestamped backups.
- Never touch the developer's real `$HOME` in automated tests.
- Group Review & Sync diffs by target agent.
EOF

  cat > "$SANDBOX/.config/patchbay/catalog.toml" <<'EOF'
schema_version = 1

[skills.rust-testing]
enabled = ["antigravity", "opencode", "kiro"]

[skills.code-review]
enabled = ["antigravity", "opencode"]

[prompts.base-rules]
order = 10
enabled = ["antigravity", "opencode", "kiro"]

[prompts.security]
order = 20
enabled = ["antigravity", "opencode", "kiro"]
EOF

  # Add an unmanaged collision at a target path to exercise conflict adoption in Review & Sync.
  printf '# Existing unmanaged security prompt\n' > "$SANDBOX/.kiro/steering/patchbay-security.md"
fi

printf '%s\n' "$SANDBOX"
