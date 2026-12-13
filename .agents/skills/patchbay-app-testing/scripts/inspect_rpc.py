#!/usr/bin/env python3
"""Tiny zero-dependency JSON-RPC 2.0 client for Rune's `--inspect-socket` Unix socket.

Examples:
  inspect_rpc.py /tmp/pb.sock hello
  inspect_rpc.py /tmp/pb.sock wait --key skills-view --timeout 5
  inspect_rpc.py /tmp/pb.sock wait --idle --timeout 5
  inspect_rpc.py /tmp/pb.sock click nav-prompts
  inspect_rpc.py /tmp/pb.sock type "rust"
  inspect_rpc.py /tmp/pb.sock key Enter
  inspect_rpc.py /tmp/pb.sock tree --keys-only
  inspect_rpc.py /tmp/pb.sock snap /tmp/live.png
"""

from __future__ import annotations

import argparse
import json
import socket
import sys
from typing import Any


def rpc_call(sock_path: str, method: str, params: dict[str, Any] | None = None, timeout: float = 15.0) -> dict[str, Any]:
    payload: dict[str, Any] = {"jsonrpc": "2.0", "id": 1, "method": method}
    if params is not None:
        payload["params"] = params
    raw = (json.dumps(payload) + "\n").encode("utf-8")

    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as sock:
        sock.settimeout(timeout)
        sock.connect(sock_path)
        sock.sendall(raw)
        chunks: list[bytes] = []
        while True:
            data = sock.recv(65536)
            if not data:
                break
            chunks.append(data)
            if b"\n" in data:
                break

    line = b"".join(chunks).split(b"\n", 1)[0].decode("utf-8")
    if not line:
        raise RuntimeError("empty response from inspect socket")
    resp = json.loads(line)
    if "error" in resp:
        err = resp["error"]
        raise RuntimeError(f"RPC error {err.get('code')}: {err.get('message')}")
    return resp.get("result", {})


def main() -> int:
    parser = argparse.ArgumentParser(description="Drive a live PatchBay Rune window via --inspect-socket")
    parser.add_argument("socket", help="Path to the Unix domain socket passed to --inspect-socket")
    parser.add_argument("--window", help="Optional Rune window key")
    sub = parser.add_subparsers(dest="cmd", required=True)

    sub.add_parser("hello", help="Handshake and list supported methods/windows")
    sub.add_parser("windows", help="List open windows")

    p_tree = sub.add_parser("tree", help="Dump live element tree JSON")
    p_tree.add_argument("--keys-only", action="store_true", help="Print only keyed elements (key, role, text/label, rect)")

    p_snap = sub.add_parser("snap", help="Capture live window PNG")
    p_snap.add_argument("path", help="Output PNG path")

    p_wait = sub.add_parser("wait", help="Wait for element key, text, idle, or frame count")
    p_wait.add_argument("--key", help="Wait until element key is mounted")
    p_wait.add_argument("--text", help="Wait until substring appears in a visible element")
    p_wait.add_argument("--idle", action="store_true", help="Wait until window stops requesting redraws")
    p_wait.add_argument("--frame", type=int, help="Wait until presented frame count reaches N")
    p_wait.add_argument("--timeout", type=float, default=10.0, help="Timeout in seconds (default: 10)")

    p_click = sub.add_parser("click", help="Click an element by Rune key")
    p_click.add_argument("key", help="Element key (e.g. nav-review, apply-sync)")

    p_type = sub.add_parser("type", help="Type text into the focused field")
    p_type.add_argument("text", help="Text to type")

    p_key = sub.add_parser("key", help="Send a logical key press (e.g. Enter, Escape, Tab)")
    p_key.add_argument("name", help="Key name")

    p_input = sub.add_parser("input", help="Send raw JSON array of Rune script events")
    p_input.add_argument("events_json", help="JSON array string of script events")

    args = parser.parse_args()
    base: dict[str, Any] = {}
    if args.window:
        base["window"] = args.window

    try:
        if args.cmd == "hello":
            res = rpc_call(args.socket, "hello")
        elif args.cmd == "windows":
            res = rpc_call(args.socket, "windows")
        elif args.cmd == "tree":
            res = rpc_call(args.socket, "tree", base or None)
            if args.keys_only:
                els = [
                    {
                        "key": e.get("key"),
                        "role": e.get("role"),
                        "text": e.get("text") or e.get("label"),
                        "rect": e.get("rect") or e.get("target"),
                    }
                    for e in res.get("elements", [])
                    if e.get("key")
                ]
                print(json.dumps(els, indent=2))
                return 0
        elif args.cmd == "snap":
            res = rpc_call(args.socket, "snap", {**base, "path": args.path})
        elif args.cmd == "wait":
            params: dict[str, Any] = {**base, "timeout": args.timeout}
            if args.key:
                params["key"] = args.key
            if args.text:
                params["text"] = args.text
            if args.idle:
                params["idle"] = True
            if args.frame is not None:
                params["frame"] = args.frame
            res = rpc_call(args.socket, "wait", params, timeout=args.timeout + 5.0)
        elif args.cmd == "click":
            res = rpc_call(args.socket, "input", {**base, "events": [{"t": 0.0, "type": "click", "key": args.key}]})
        elif args.cmd == "type":
            res = rpc_call(args.socket, "input", {**base, "events": [{"t": 0.0, "type": "type", "text": args.text}]})
        elif args.cmd == "key":
            res = rpc_call(args.socket, "input", {**base, "events": [{"t": 0.0, "type": "key", "name": args.name}]})
        elif args.cmd == "input":
            events = json.loads(args.events_json)
            res = rpc_call(args.socket, "input", {**base, "events": events})
        else:
            raise RuntimeError(f"unsupported command: {args.cmd}")
    except Exception as exc:
        print(f"error: {exc}", file=sys.stderr)
        return 1

    print(json.dumps(res, indent=2))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
