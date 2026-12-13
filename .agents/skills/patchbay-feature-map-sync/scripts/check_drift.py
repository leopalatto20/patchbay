#!/usr/bin/env python3
"""Zero-dependency drift auditor for PatchBay's feature map and testing skill.

Mechanically checks `.agents/feature-map.md`, `.agents/skills/patchbay-app-testing/SKILL.md`,
and `AGENTS.md` files against the Rust workspace so agents catch stale paths, unmapped files,
and missing scenes, worker commands, CLI subcommands, agents, lint rules, or UI keys.

Examples:
  .agents/skills/patchbay-feature-map-sync/scripts/check_drift.py
  .agents/skills/patchbay-feature-map-sync/scripts/check_drift.py --changed
  .agents/skills/patchbay-feature-map-sync/scripts/check_drift.py --since main
"""

from __future__ import annotations

import argparse
import re
import subprocess
import sys
from pathlib import Path

FEATURE_MAP = ".agents/feature-map.md"
TESTING_SKILL = ".agents/skills/patchbay-app-testing/SKILL.md"
ROOT_AGENTS = "AGENTS.md"

# Thin boilerplate files that don't require their own dedicated line in feature-map.md.
IGNORED_UNMAPPED_FILES = {
    "crates/patchbay-adapters/src/lib.rs",
    "crates/patchbay-adapters/src/import/mod.rs",
    "crates/patchbay-app/src/tests/mod.rs",
    "crates/patchbay-app/src/tests/fixtures.rs",
    "crates/patchbay-core/src/lib.rs",
    "crates/patchbay-core/tests/store_tests.rs",
    "crates/patchbay-lint/src/main.rs",
}


def find_repo_root() -> Path:
    try:
        out = subprocess.check_output(
            ["git", "rev-parse", "--show-toplevel"],
            stderr=subprocess.DEVNULL,
            text=True,
        ).strip()
        if out:
            return Path(out)
    except Exception:
        pass
    cur = Path(__file__).resolve().parent
    for parent in (cur, *cur.parents):
        if (parent / "Cargo.toml").is_file() and (parent / ".agents").is_dir():
            return parent
    raise RuntimeError("could not locate PatchBay repository root")


def expand_braces(path_str: str) -> list[str]:
    match = re.search(r"\{([^{}]+)\}", path_str)
    if not match:
        return [path_str]
    prefix = path_str[: match.start()]
    suffix = path_str[match.end() :]
    out: list[str] = []
    for part in match.group(1).split(","):
        out.extend(expand_braces(f"{prefix}{part.strip()}{suffix}"))
    return out


def extract_backtick_paths(text: str, prefixes: tuple[str, ...]) -> list[str]:
    paths: list[str] = []
    for raw in re.findall(r"`([^`\n]+)`", text):
        token = raw.strip()
        if " " in token or "\t" in token:
            continue
        if token == "Cargo.toml" or token.startswith(prefixes):
            if "*" in token or "<" in token or ">" in token:
                continue
            for expanded in expand_braces(token):
                paths.append(expanded)
    return sorted(set(paths))


def check_broken_paths(root: Path) -> list[str]:
    issues: list[str] = []
    repo_docs = [FEATURE_MAP, TESTING_SKILL, ROOT_AGENTS]
    for rel_doc in repo_docs:
        doc_path = root / rel_doc
        if not doc_path.is_file():
            issues.append(f"[MISSING DOC] {rel_doc} does not exist")
            continue
        text = doc_path.read_text(encoding="utf-8")
        for ref in extract_backtick_paths(text, ("crates/", ".agents/", "docs/")):
            if not (root / ref).exists():
                issues.append(f"[DEAD PATH] {rel_doc} references missing path `{ref}`")

    for crate_agents in sorted((root / "crates").glob("*/AGENTS.md")):
        crate_dir = crate_agents.parent
        rel_doc = crate_agents.relative_to(root).as_posix()
        text = crate_agents.read_text(encoding="utf-8")
        for ref in extract_backtick_paths(text, ("src/", "tests/")):
            if not (crate_dir / ref).exists():
                issues.append(f"[DEAD PATH] {rel_doc} references missing path `{ref}`")

    return issues


def check_unmapped_files(root: Path, feature_map_text: str) -> list[str]:
    issues: list[str] = []
    # Only count paths documented inside Feature-by-Feature Map so generic directory
    # mentions in Cross-Cutting Checklists (e.g. `crates/patchbay-app/src/ui/`) don't
    # mask newly added modules.
    feature_map_section = extract_section(feature_map_text, "## Feature-by-Feature Map") or feature_map_text
    explicit_refs = set(extract_backtick_paths(feature_map_section, ("crates/",)))
    # Only submodule directory refs (`crates/<crate>/src/<submod>/`) cover child files;
    # broad prefixes like `crates/` or `crates/<crate>/src/` must never mask unmapped modules.
    dir_refs = {
        ref.rstrip("/") + "/"
        for ref in explicit_refs
        if ref.endswith("/") and len(Path(ref).parts) >= 4
    }

    # Also support shorthand siblings on the same line, e.g.:
    # `crates/patchbay-core/src/store/atomic.rs` & `backup.rs`
    shorthand_refs: set[str] = set()
    for line in feature_map_section.splitlines():
        tokens = re.findall(r"`([^`\n]+)`", line)
        last_dir: str | None = None
        for token in tokens:
            if token.startswith("crates/") and "/" in token:
                for expanded in expand_braces(token):
                    if expanded.endswith("/"):
                        last_dir = expanded.rstrip("/")
                    else:
                        last_dir = str(Path(expanded).parent)
            elif last_dir and token.endswith(".rs") and "/" not in token:
                shorthand_refs.add(f"{last_dir}/{token}")

    all_mapped = explicit_refs | shorthand_refs

    for rs_file in sorted((root / "crates").rglob("*.rs")):
        rel = rs_file.relative_to(root).as_posix()
        if rel in IGNORED_UNMAPPED_FILES:
            continue
        if rel in all_mapped:
            continue
        if any(rel.startswith(d) for d in dir_refs):
            continue
        issues.append(f"[UNMAPPED FILE] `{rel}` is not referenced in {FEATURE_MAP}")

    return issues


def extract_enum_variants(source: str, enum_name: str) -> list[str]:
    pattern = re.compile(rf"pub\s+enum\s+{re.escape(enum_name)}\s*\{{", re.MULTILINE)
    match = pattern.search(source)
    if not match:
        return []
    start = match.end()
    depth = 1
    pos = start
    while pos < len(source) and depth > 0:
        ch = source[pos]
        if ch == "{":
            depth += 1
        elif ch == "}":
            depth -= 1
        pos += 1
    body = source[start : pos - 1]

    variants: list[str] = []
    inner_depth = 0
    for line in body.splitlines():
        stripped = line.strip()
        if inner_depth == 0 and stripped and not stripped.startswith(("//", "#[")):
            m = re.match(r"([A-Z][A-Za-z0-9_]*)\b", stripped)
            if m:
                variants.append(m.group(1))
        inner_depth += line.count("{") - line.count("}")
    return variants


def extract_scenes(main_rs: str) -> list[str]:
    m = re.search(r"scenes\s*:\s*&\[(.*?)\]\s*,", main_rs, re.DOTALL)
    if not m:
        return []
    return re.findall(r'\(\s*"([a-z0-9-]+)"\s*,', m.group(1))


def check_scenes(root: Path, feature_map_text: str, testing_skill_text: str) -> list[str]:
    issues: list[str] = []
    main_rs = (root / "crates/patchbay-app/src/main.rs").read_text(encoding="utf-8")
    code_scenes = extract_scenes(main_rs)

    for scene in code_scenes:
        if f"`{scene}`" not in feature_map_text:
            issues.append(f"[SCENE DRIFT] Scene `{scene}` in main.rs is missing from {FEATURE_MAP}")
        if not re.search(rf"(?m)^#\s*{re.escape(scene)}\s*$", testing_skill_text):
            issues.append(
                f"[SCENE DRIFT] Scene `{scene}` in main.rs is missing from `--list-scenes` block in {TESTING_SKILL}"
            )

    # Check for stale scenes listed in testing skill's --list-scenes block.
    block_match = re.search(
        r"patchbay-app --list-scenes\n((?:# [a-z0-9-]+\n)+)", testing_skill_text
    )
    if block_match:
        doc_scenes = re.findall(r"# ([a-z0-9-]+)", block_match.group(1))
        for scene in doc_scenes:
            if scene not in code_scenes:
                issues.append(
                    f"[STALE SCENE] Scene `{scene}` in {TESTING_SKILL} is no longer registered in main.rs"
                )

    return issues


def check_worker_commands(root: Path, feature_map_text: str) -> list[str]:
    issues: list[str] = []
    worker_mod = (root / "crates/patchbay-app/src/worker/mod.rs").read_text(encoding="utf-8")
    for variant in extract_enum_variants(worker_mod, "Command"):
        if f"`{variant}`" not in feature_map_text:
            issues.append(
                f"[COMMAND DRIFT] Worker Command `{variant}` (worker/mod.rs) is not documented in {FEATURE_MAP}"
            )
    return issues


def check_cli_commands(root: Path, feature_map_text: str, testing_skill_text: str) -> list[str]:
    issues: list[str] = []
    cli_rs = (root / "crates/patchbay-cli/src/cli.rs").read_text(encoding="utf-8")
    for variant in extract_enum_variants(cli_rs, "Command"):
        if f"`{variant}`" not in feature_map_text:
            issues.append(
                f"[CLI DRIFT] CLI Command `{variant}` (cli.rs) is missing from {FEATURE_MAP}"
            )
        subcmd = variant.lower()
        if not re.search(rf'\b{re.escape(subcmd)}\b', testing_skill_text):
            issues.append(
                f"[CLI DRIFT] CLI subcommand `{subcmd}` is missing from {TESTING_SKILL}"
            )
    return issues


def extract_agent_slugs(root: Path) -> list[str]:
    model_rs = (root / "crates/patchbay-core/src/model.rs").read_text(encoding="utf-8")
    return [v.lower() for v in extract_enum_variants(model_rs, "AgentId")]


def check_agents(root: Path, feature_map_text: str, testing_skill_text: str) -> list[str]:
    issues: list[str] = []
    model_rs = (root / "crates/patchbay-core/src/model.rs").read_text(encoding="utf-8")
    for variant in extract_enum_variants(model_rs, "AgentId"):
        slug = variant.lower()
        if slug not in feature_map_text.lower():
            issues.append(f"[AGENT DRIFT] AgentId `{variant}` is missing from {FEATURE_MAP}")
        if slug not in testing_skill_text.lower():
            issues.append(f"[AGENT DRIFT] AgentId `{variant}` is missing from {TESTING_SKILL}")
    return issues


def check_lint_rules(root: Path, feature_map_text: str) -> list[str]:
    issues: list[str] = []
    lint_rs = (root / "crates/patchbay-lint/src/lib.rs").read_text(encoding="utf-8")
    code_rules = sorted(set(re.findall(r'rule:\s*"([a-z0-9-]+)"', lint_rs)))
    for rule in code_rules:
        if f"`{rule}`" not in feature_map_text:
            issues.append(
                f"[LINT RULE DRIFT] patchbay-lint rule `{rule}` is missing from {FEATURE_MAP} §9"
            )

    sec9 = extract_section(feature_map_text, "### 9. Explicit State-Machine Linting (`patchbay-lint`)")
    if sec9:
        lib_line = next(
            (line for line in sec9.splitlines() if "crates/patchbay-lint/src/lib.rs" in line), ""
        )
        for token in re.findall(r"`([a-z]+-[a-z0-9-]+)`", lib_line):
            if token not in code_rules:
                issues.append(
                    f"[STALE LINT RULE] Rule `{token}` in {FEATURE_MAP} §9 is not in crates/patchbay-lint/src/lib.rs"
                )
    return issues


def extract_section(text: str, heading: str) -> str:
    level = len(heading) - len(heading.lstrip("#"))
    pattern = re.compile(rf"(?m)^{re.escape(heading)}\s*$")
    match = pattern.search(text)
    if not match:
        return ""
    rest = text[match.end() :]
    next_heading = re.search(rf"(?m)^#{{1,{level}}}\s+", rest)
    return rest[: next_heading.start()] if next_heading else rest


def check_ui_keys(root: Path, testing_skill_text: str) -> list[str]:
    issues: list[str] = []
    ui_dir = root / "crates/patchbay-app/src/ui"
    state_dir = root / "crates/patchbay-app/src/state"
    ui_sources: dict[str, str] = {}
    for p in sorted(ui_dir.rglob("*.rs")):
        ui_sources[p.relative_to(root).as_posix()] = p.read_text(encoding="utf-8")
    all_ui_text = "\n".join(ui_sources.values())
    all_state_text = "\n".join(p.read_text(encoding="utf-8") for p in sorted(state_dir.rglob("*.rs")))
    agent_slugs = extract_agent_slugs(root)

    sec5 = extract_section(testing_skill_text, "## 5. Interactive Element Key Reference")
    if not sec5:
        return [f"[MISSING SECTION] Could not find Section 5 in {TESTING_SKILL}"]

    # 1. Forward check: interactive widget keys & nav items in ui/ should appear in Section 5.
    widget_call = re.compile(
        r"\b(?:button|agent_toggle|segment_tab)\s*\(\s*[^,]+,\s*(?:format!\(\s*)?\"([^\"]+)\"",
        re.DOTALL,
    )
    nav_call = re.compile(r"\bnav_item\s*\([^)]*?\"(nav-[a-z0-9-]+)\"", re.DOTALL)
    for rel, src in ui_sources.items():
        if rel.endswith("widgets.rs"):
            continue
        for raw_key in widget_call.findall(src):
            prefix = raw_key.split("{", 1)[0]
            if not prefix or prefix == "-":
                continue
            if prefix not in sec5:
                issues.append(
                    f"[UI KEY DRIFT] Interactive key `{raw_key}` in `{rel}` is missing from {TESTING_SKILL} §5"
                )
        for nav_key in nav_call.findall(src):
            if f"`{nav_key}`" not in sec5:
                issues.append(
                    f"[UI KEY DRIFT] Sidebar nav key `{nav_key}` in `{rel}` is missing from {TESTING_SKILL} §5"
                )

    # 2. Reverse check: documented key patterns in Section 5 should still exist in ui/ (or state/).
    ignored_tokens = {
        "crates/patchbay-app/src/ui/",
        ".key(...)",
        "--tree /tmp/tree.json",
        "ui/mod.rs",
        "ui/skills.rs",
        "ui/prompts/",
        "ui/prompts/editor.rs",
        "ui/prompts/preview.rs",
        "ui/review/",
        "ui/review/backups.rs",
        *agent_slugs,
        "<agent>",
        "<row_key>",
        "<agent>:<tilde_path_with_underscores>",
        "/",
        "Confirm delete",
    }
    for token in re.findall(r"`([^`\n]+)`", sec5):
        tok = token.strip()
        if tok in ignored_tokens or " " in tok or tok.startswith("--") or tok.endswith(".rs"):
            continue
        static_prefix = re.split(r"<[^>]+>", tok, maxsplit=1)[0]
        if not static_prefix:
            continue
        if f'"{static_prefix}' in all_ui_text:
            continue
        # Handle enum-expanded keys like `filter-status-all` (prefix `filter-status-` + enum `all`).
        if static_prefix.startswith("filter-status-"):
            suffix = static_prefix.removeprefix("filter-status-")
            if '"filter-status-' in all_ui_text and f'"{suffix}"' in all_state_text:
                continue
        # Handle agent-expanded keys like `preview-agent-antigravity` (`preview-agent-{}`).
        matched_agent_prefix = False
        for slug in agent_slugs:
            if static_prefix.endswith(f"-{slug}"):
                base = static_prefix[: -len(slug)]
                if f'"{base}' in all_ui_text:
                    matched_agent_prefix = True
                    break
        if matched_agent_prefix:
            continue
        issues.append(
            f"[STALE UI KEY] Documented key `{tok}` in {TESTING_SKILL} §5 was not found in crates/patchbay-app/src/ui/"
        )

    return issues


def map_changed_file_to_targets(rel: str) -> list[str]:
    if rel.startswith("crates/") and not rel.endswith(".rs"):
        return []
    targets: list[str] = []
    if rel == "crates/patchbay-app/src/main.rs":
        targets += [
            f"{FEATURE_MAP} §1 (App Shell & Scenes)",
            f"{TESTING_SKILL} §3 (Static Scene Snapshots)",
            "crates/patchbay-app/AGENTS.md",
        ]
    elif rel.startswith("crates/patchbay-app/src/ui/skills.rs") or rel.startswith(
        "crates/patchbay-app/src/state/skills.rs"
    ):
        targets += [
            f"{FEATURE_MAP} §2 (Skills Management View & Import Flow) & Quick Triage",
            f"{TESTING_SKILL} §5 (Skills View keys)",
            "crates/patchbay-app/AGENTS.md",
        ]
    elif rel.startswith("crates/patchbay-app/src/ui/prompts/") or rel.startswith(
        "crates/patchbay-app/src/state/prompts.rs"
    ) or rel == "crates/patchbay-app/src/snapshot/preview.rs":
        targets += [
            f"{FEATURE_MAP} §3 (Global System Prompts Workbench) & Quick Triage",
            f"{TESTING_SKILL} §5 (System Prompts keys)",
            "crates/patchbay-app/AGENTS.md",
        ]
    elif rel.startswith("crates/patchbay-app/src/ui/review/") or rel.startswith(
        "crates/patchbay-app/src/state/review.rs"
    ) or rel == "crates/patchbay-app/src/snapshot/review.rs":
        targets += [
            f"{FEATURE_MAP} §4 (Review, Diffs, Apply Sync & Rollback) & Quick Triage",
            f"{TESTING_SKILL} §5 (Review & Sync keys)",
            "crates/patchbay-app/AGENTS.md",
        ]
    elif rel.startswith("crates/patchbay-app/src/ui/") or rel.startswith(
        "crates/patchbay-app/src/state/"
    ):
        targets += [
            f"{FEATURE_MAP} §1 (App Shell) & relevant feature section",
            f"{TESTING_SKILL} §5 (Interactive Element Key Reference)",
            "crates/patchbay-app/AGENTS.md",
        ]
    elif rel.startswith("crates/patchbay-app/src/worker/") or rel.startswith(
        "crates/patchbay-app/src/snapshot/"
    ):
        targets += [
            f"{FEATURE_MAP} §5 (Background Worker & Snapshot Architecture) & affected feature section",
            "crates/patchbay-app/AGENTS.md",
        ]
    elif rel.startswith("crates/patchbay-adapters/"):
        targets += [
            f"{FEATURE_MAP} §2/§3/§6 (Adapters, Discovery, Import, Render) & Quick Triage",
            f"{TESTING_SKILL} scripts/seed_sandbox.sh (if agent paths or fixtures changed)",
            "crates/patchbay-adapters/AGENTS.md",
        ]
    elif rel.startswith("crates/patchbay-core/src/sync/"):
        targets += [
            f"{FEATURE_MAP} §4 (Core Sync Engine) & Quick Triage",
            "crates/patchbay-core/AGENTS.md",
        ]
    elif rel.startswith("crates/patchbay-core/"):
        targets += [
            f"{FEATURE_MAP} §7 (Canonical Store & Domain Model) & Quick Triage",
            f"{TESTING_SKILL} §1 / scripts/seed_sandbox.sh (if catalog/config schema or AgentId changed)",
            "crates/patchbay-core/AGENTS.md",
        ]
    elif rel.startswith("crates/patchbay-cli/"):
        targets += [
            f"{FEATURE_MAP} §8 (CLI) & Quick Triage",
            f"{TESTING_SKILL} §7 (CLI Testing)",
            "crates/patchbay-cli/AGENTS.md",
        ]
    elif rel.startswith("crates/patchbay-lint/"):
        targets += [
            f"{FEATURE_MAP} §9 (Explicit State-Machine Linting) & Quick Triage",
            f"{TESTING_SKILL} Troubleshooting (if new lint rule affects UI/state authoring)",
        ]
    elif rel == "Cargo.toml":
        targets += [f"{FEATURE_MAP} §9 (workspace lints) & AGENTS.md (if workspace crates changed)"]
    return targets


def get_changed_files(root: Path, since: str | None, working_tree: bool) -> list[str]:
    files: set[str] = set()
    if since:
        out = subprocess.check_output(
            ["git", "diff", "--name-only", f"{since}...HEAD"],
            cwd=root,
            text=True,
        )
        files.update(line.strip() for line in out.splitlines() if line.strip())
    if working_tree or since:
        status = subprocess.check_output(
            ["git", "status", "--porcelain"],
            cwd=root,
            text=True,
        )
        for line in status.splitlines():
            if not line.strip():
                continue
            path_part = line[3:].strip()
            if " -> " in path_part:
                path_part = path_part.split(" -> ", 1)[1].strip()
            files.add(path_part)
    return sorted(files)


def print_impact_report(root: Path, since: str | None, working_tree: bool) -> None:
    changed = get_changed_files(root, since, working_tree)
    label = f"`{since}...HEAD` + working tree" if since else "working tree"
    print(f"=== Doc Sync Impact Report ({label}) ===")
    if not changed:
        print("No changed files detected.\n")
        return

    by_target: dict[str, list[str]] = {}
    for rel in changed:
        for target in map_changed_file_to_targets(rel):
            by_target.setdefault(target, []).append(rel)

    if not by_target:
        print(f"{len(changed)} file(s) changed, none under tracked Rust crates.\n")
        return

    print("Review these doc sections for the touched code:")
    for target, src_files in sorted(by_target.items()):
        print(f"  - {target}")
        for f in src_files:
            print(f"      <- {f}")
    print()


def main() -> int:
    parser = argparse.ArgumentParser(
        description="Audit PatchBay feature map and testing skill for drift against the codebase."
    )
    parser.add_argument(
        "--since",
        metavar="GIT_REF",
        help="Print a doc-update impact report for files changed since GIT_REF (e.g. main).",
    )
    parser.add_argument(
        "--changed",
        action="store_true",
        help="Print a doc-update impact report for uncommitted working-tree changes.",
    )
    args = parser.parse_args()

    root = find_repo_root()
    if args.since or args.changed:
        print_impact_report(root, args.since, args.changed)

    feature_map_text = (root / FEATURE_MAP).read_text(encoding="utf-8")
    testing_skill_text = (root / TESTING_SKILL).read_text(encoding="utf-8")

    issues: list[str] = []
    issues.extend(check_broken_paths(root))
    issues.extend(check_unmapped_files(root, feature_map_text))
    issues.extend(check_scenes(root, feature_map_text, testing_skill_text))
    issues.extend(check_worker_commands(root, feature_map_text))
    issues.extend(check_cli_commands(root, feature_map_text, testing_skill_text))
    issues.extend(check_agents(root, feature_map_text, testing_skill_text))
    issues.extend(check_lint_rules(root, feature_map_text))
    issues.extend(check_ui_keys(root, testing_skill_text))

    if issues:
        print(f"=== Drift Audit: {len(issues)} issue(s) found ===")
        for issue in issues:
            print(f"  * {issue}")
        return 1

    print("=== Drift Audit: OK (0 issues) ===")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
