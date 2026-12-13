#!/usr/bin/env python3
"""Zero-dependency verification harness for PatchBay (desktop app + CLI).

Subcommands:
  doctor SANDBOX                     read-only: is this build + sandbox worth driving?
  drive  --sandbox S --out DIR --name N [--script F.json | --scene NAME] [--expect KEY ...]
                                     headless app run -> PNG + tree + log + summary in DIR
  cli    --sandbox S --out DIR --name N -- <patchbay args>
                                     CLI run -> command, stdout, stderr, exit code in DIR
  files  SANDBOX                     list agent/store files with symlink targets and short hashes
  keys   TREE.json [--prefix P]      print keyed elements of a saved tree (key | role | text | a11y states)

Run from anywhere inside the repo. Never sets HOME for cargo; only for the compiled app binary.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import re
import subprocess
import sys
import tempfile
from pathlib import Path

SANDBOX_PREFIX = "patchbay-sandbox-"
AGENT_DIRS = [".config/patchbay", ".gemini/config", ".config/opencode", ".kiro", ".agents/skills"]
DEFAULT_SIZE = "1100x680"


def repo_root() -> Path:
    out = subprocess.run(["git", "rev-parse", "--show-toplevel"], capture_output=True, text=True)
    if out.returncode == 0 and out.stdout.strip():
        return Path(out.stdout.strip())
    return Path(__file__).resolve().parents[4]


ROOT = repo_root()
APP = ROOT / "target/debug/patchbay-app"
CLI = ROOT / "target/debug/patchbay"


def fail(msg: str) -> int:
    print(f"FAIL: {msg}", file=sys.stderr)
    return 1


def check_sandbox(sandbox: str) -> Path:
    # Keep the path exactly as seed_sandbox.sh printed it (/tmp/..., not /private/tmp/...):
    # the sync manifest stores absolute paths, so a resolved HOME turns every managed
    # target into a spurious conflict.
    path = Path(os.path.abspath(sandbox))
    real_home = Path(os.path.expanduser("~")).resolve()
    if path.resolve() == real_home or real_home.is_relative_to(path.resolve()):
        raise SystemExit(fail(f"refusing to use {path}: it is (or contains) the real $HOME"))
    if not path.name.startswith(SANDBOX_PREFIX) or not path.is_dir():
        raise SystemExit(fail(f"{path} is not a sandbox from seed_sandbox.sh"))
    return path


def newest_source_mtime() -> float:
    newest = 0.0
    for pattern in ("crates/**/*.rs", "crates/*/Cargo.toml", "Cargo.toml", "Cargo.lock"):
        for p in ROOT.glob(pattern):
            newest = max(newest, p.stat().st_mtime)
    return newest


def tree_elements(tree_path: Path) -> list[dict]:
    """Element list with accessibility `states` (checked, selected, disabled, ...) merged in by key."""
    data = json.loads(tree_path.read_text(encoding="utf-8"))
    states: dict[str, list[str]] = {}
    stack = [data.get("accessibility") or {}]
    while stack:
        node = stack.pop()
        if node.get("key") and node.get("states"):
            states[node["key"]] = node["states"]
        stack.extend(node.get("children", []))
    elements = data.get("elements", [])
    for e in elements:
        if e.get("key") in states:
            e["states"] = [st for st in states[e["key"]] if st != "focused"]
    return elements


def describe(e: dict) -> str:
    text = e.get("text") or e.get("label") or ""
    extra = f" | {','.join(e['states'])}" if e.get("states") else ""
    return f"{e['key']} | {e.get('role', '')} | {text}{extra}"


def run_app(sandbox: Path, out: Path, name: str, args: list[str]) -> tuple[int, str, Path, Path]:
    out.mkdir(parents=True, exist_ok=True)
    png, tree, log = out / f"{name}.png", out / f"{name}.tree.json", out / f"{name}.log"
    for stale in (png, tree, log, out / f"{name}.summary.txt"):
        stale.unlink(missing_ok=True)
    cmd = [str(APP), *args, "--realtime", "--chrome", "--size", DEFAULT_SIZE, "--scale", "2",
           "--theme", "dark", "--tree", str(tree), "--snap", str(png)]
    env = {**os.environ, "HOME": str(sandbox)}
    # cwd is a scratch dir so a mistyped flag can never drop stray files into the repo.
    with tempfile.TemporaryDirectory() as scratch:
        proc = subprocess.run(cmd, env=env, cwd=scratch, capture_output=True, text=True)
    combined = f"$ HOME={sandbox} {' '.join(cmd)}\n--- exit {proc.returncode}\n{proc.stdout}{proc.stderr}"
    log.write_text(combined, encoding="utf-8")
    return proc.returncode, proc.stdout + proc.stderr, png, tree


def chrome_overlaps(output: str) -> int | None:
    m = re.search(r"traffic lights at .*?, (\d+) overlapping elements", output)
    return int(m.group(1)) if m else None


def cmd_doctor(a: argparse.Namespace) -> int:
    problems: list[str] = []
    for binary in (APP, CLI):
        if not binary.is_file():
            problems.append(f"missing {binary.relative_to(ROOT)} (run: cargo build -p patchbay-app -p patchbay-cli)")
    if not problems:
        stale = newest_source_mtime()
        for binary in (APP, CLI):
            if binary.stat().st_mtime < stale:
                problems.append(f"{binary.name} is older than the sources (run: cargo build -p patchbay-app -p patchbay-cli)")
    if problems:
        for p in problems:
            print(f"  x {p}")
        return fail("build not ready")
    print("  ok binaries built and newer than sources")

    sandbox = check_sandbox(a.sandbox)
    print(f"  ok sandbox {sandbox}")

    status = subprocess.run([str(CLI), "--home", str(sandbox), "status"], capture_output=True, text=True)
    if status.returncode != 0 or "(initialized)" not in status.stdout:
        print(status.stdout + status.stderr)
        return fail("`patchbay status` failed or store not initialized")
    print("  ok patchbay status: store initialized")

    with tempfile.TemporaryDirectory() as tmp:
        code, output, _, tree = run_app(sandbox, Path(tmp), "doctor", ["--scene", "skills", "--at", "0.8"])
        if code != 0 or not tree.is_file():
            print(output)
            return fail("patchbay-app headless render failed")
        by_key = {e.get("key"): e for e in tree_elements(tree) if e.get("key")}
    label = (by_key.get("worker-label") or {}).get("text")
    if label != "Idle" or "skills-view" not in by_key:
        return fail(f"app did not reach a loaded, idle Skills view (worker-label={label!r})")
    print("  ok app loads the Skills view with the worker Idle")
    overlaps = chrome_overlaps(output)
    print(f"  {'ok' if overlaps == 0 else 'x '} traffic-light overlap: {overlaps}")
    print("DOCTOR OK")
    return 0


def cmd_drive(a: argparse.Namespace) -> int:
    sandbox = check_sandbox(a.sandbox)
    out = Path(a.out)
    args: list[str] = []
    at = a.at
    if a.script:
        script = Path(a.script).resolve()
        events = json.loads(script.read_text(encoding="utf-8"))
        args += ["--script", str(script)]
        if at is None:
            last = max((float(e.get("t", 0)) for e in events), default=0.0)
            at = last + 0.8
    if a.scene:
        args += ["--scene", a.scene]
    args += ["--at", str(at if at is not None else 0.8)]

    code, output, png, tree = run_app(sandbox, out, a.name, args)
    errors: list[str] = []
    if code != 0:
        tail = [ln for ln in output.strip().splitlines() if not ln.startswith("rune: ")][-3:]
        errors.append(f"patchbay-app exited {code}: {' / '.join(tail)}")
    elements = tree_elements(tree) if tree.is_file() else []
    keyed = [e for e in elements if e.get("key")]
    keys = {e["key"] for e in keyed}
    for k in a.expect or []:
        if k not in keys:
            errors.append(f"expected key {k!r} is not mounted")
    for k in a.absent or []:
        if k in keys:
            errors.append(f"key {k!r} should be absent but is mounted")
    for pair in a.expect_text or []:
        k, _, want = pair.partition("=")
        got = next((e.get("text") or e.get("label") or "" for e in keyed if e["key"] == k), None)
        if got is None or want not in got:
            errors.append(f"key {k!r} text/label {got!r} does not contain {want!r}")
    for pair in a.expect_state or []:
        k, _, want = pair.partition("=")
        got = next((e.get("states", []) for e in keyed if e["key"] == k), None)
        if got is None or want not in got:
            errors.append(f"key {k!r} states {got!r} do not include {want!r}")
    overlaps = chrome_overlaps(output)
    if overlaps:
        errors.append(f"{overlaps} element(s) overlap the macOS traffic lights")

    lines = [f"run: {a.name}", f"exit: {code}", f"traffic-light overlap: {overlaps}",
             f"png: {png}", f"tree: {tree}", "--- interactive keys"]
    prefix = a.prefix or ""
    lines += [describe(e) for e in keyed
              if e["key"].startswith(prefix) and (e.get("role") in ("button", "textbox", "textbox-multiline") or e.get("focusable"))]
    lines += [f"ERROR: {err}" for err in errors]
    summary = "\n".join(lines)
    (out / f"{a.name}.summary.txt").write_text(summary + "\n", encoding="utf-8")
    print(summary)
    return 1 if errors else 0


def cmd_cli(a: argparse.Namespace) -> int:
    sandbox = check_sandbox(a.sandbox)
    out = Path(a.out)
    out.mkdir(parents=True, exist_ok=True)
    rest = a.args[1:] if a.args[:1] == ["--"] else a.args
    cmd = [str(CLI), "--home", str(sandbox), *rest]
    proc = subprocess.run(cmd, capture_output=True, text=True)
    record = f"$ {' '.join(cmd)}\n--- exit {proc.returncode}\n--- stdout\n{proc.stdout}--- stderr\n{proc.stderr}"
    (out / f"{a.name}.cli.txt").write_text(record, encoding="utf-8")
    print(record)
    return proc.returncode


def cmd_files(a: argparse.Namespace) -> int:
    sandbox = check_sandbox(a.sandbox)
    for rel in AGENT_DIRS:
        base = sandbox / rel
        if not base.exists():
            continue
        for p in sorted(base.rglob("*")):
            r = p.relative_to(sandbox).as_posix()
            if "/backups/" in f"/{r}/" or r.endswith(".lock"):
                continue
            if p.is_symlink():
                print(f"~/{r} -> {os.readlink(p)}")
            elif p.is_file():
                digest = hashlib.sha256(p.read_bytes()).hexdigest()[:10]
                print(f"~/{r} [{digest}]")
    return 0


def cmd_keys(a: argparse.Namespace) -> int:
    if not Path(a.tree).is_file():
        return fail(f"no tree at {a.tree} (did the drive fail?)")
    for e in tree_elements(Path(a.tree)):
        if e.get("key") and e["key"].startswith(a.prefix or ""):
            print(describe(e))
    return 0


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = parser.add_subparsers(dest="cmd", required=True)

    p = sub.add_parser("doctor")
    p.add_argument("sandbox")
    p.set_defaults(fn=cmd_doctor)

    p = sub.add_parser("drive")
    p.add_argument("--sandbox", required=True)
    p.add_argument("--out", required=True, help="evidence directory (kept after cleanup)")
    p.add_argument("--name", required=True, help="artifact basename")
    p.add_argument("--script", help="Rune --script JSON events file")
    p.add_argument("--scene", help="Rune scene from `patchbay-app --list-scenes`")
    p.add_argument("--at", type=float, help="capture time; default: last event t + 0.8")
    p.add_argument("--expect", action="append", metavar="KEY", help="key that must be mounted")
    p.add_argument("--absent", action="append", metavar="KEY", help="key that must not be mounted")
    p.add_argument("--expect-text", action="append", metavar="KEY=TEXT", help="key whose text/label contains TEXT")
    p.add_argument("--expect-state", action="append", metavar="KEY=STATE", help="key whose a11y states include STATE (checked, unchecked, selected, disabled, expanded, ...)")
    p.add_argument("--prefix", help="only list interactive keys with this prefix")
    p.set_defaults(fn=cmd_drive)

    p = sub.add_parser("cli")
    p.add_argument("--sandbox", required=True)
    p.add_argument("--out", required=True)
    p.add_argument("--name", required=True)
    p.add_argument("args", nargs=argparse.REMAINDER)
    p.set_defaults(fn=cmd_cli)

    p = sub.add_parser("files")
    p.add_argument("sandbox")
    p.set_defaults(fn=cmd_files)

    p = sub.add_parser("keys")
    p.add_argument("tree")
    p.add_argument("--prefix")
    p.set_defaults(fn=cmd_keys)

    a = parser.parse_args()
    return a.fn(a)


if __name__ == "__main__":
    raise SystemExit(main())
