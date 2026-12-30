#!/usr/bin/env python3
"""Verify the frontend/shared Rust boundary in local manifests and the selected Cargo graph."""
import argparse
import json
from pathlib import Path
import re
import subprocess
import sys
import tomllib

FRONT = Path(__file__).resolve().parents[1]
ROOT = FRONT.parents[1]
TABLES = ("dependencies", "dev-dependencies", "build-dependencies")

def manifest(path):
    with path.open("rb") as f:
        return tomllib.load(f)

def dependency_names(data, inherited):
    for group in (data, *data.get("target", {}).values()):
        for table in TABLES:
            for alias, spec in group.get(table, {}).items():
                if isinstance(spec, dict) and spec.get("workspace"):
                    spec = inherited.get(alias, spec)
                yield spec.get("package", alias) if isinstance(spec, dict) else alias

def gpui(name):
    value = name.replace("_", "-")
    return value == "gpui" or value.startswith("gpui-")

def webview(name):
    value = name.replace("_", "-")
    return (value in {"tauri", "wry", "webkit2gtk", "webview2-com", "objc2-web-kit", "javascriptcore-rs"}
            or value.startswith(("tauri-", "webkit2gtk-", "webview2-com-", "javascriptcore-rs-")))

def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--target", help="optional Rust target triple; this inspects dependencies, not runtime")
    parser.add_argument("--cargo", default="cargo")
    args = parser.parse_args()
    inherited = manifest(ROOT / "Cargo.toml").get("workspace", {}).get("dependencies", {})
    manifests = sorted((ROOT / "crates").glob("*/Cargo.toml"))
    if not manifests:
        parser.error("no shared manifests found")
    leaks = {str(p.relative_to(ROOT)): sorted(set(n for n in dependency_names(manifest(p), inherited) if gpui(n) or webview(n)))
             for p in manifests}
    leaks = {p: names for p,names in leaks.items() if names}
    cmd = [args.cargo, "tree", "--locked", "--offline", "--edges", "normal,build",
           "--prefix", "none", "--format", "{p}"]
    if args.target:
        cmd.extend(["--target", args.target])
    proc = subprocess.run(cmd, cwd=FRONT, text=True, capture_output=True)
    if proc.returncode:
        print(proc.stderr.strip(), file=sys.stderr)
        return proc.returncode
    packages = set()
    for line in proc.stdout.splitlines():
        if line.strip():
            match = re.match(r"^([\w-]+) v\d", line.strip())
            if not match:
                raise ValueError(f"unrecognized cargo tree output: {line[:100]}")
            packages.add(match[1])
    blocked = sorted(n for n in packages if webview(n))
    result = {"scope": "manifest/locked dependency graph, not native runtime or compilation",
              "target": args.target or "host", "shared_manifests": len(manifests),
              "shared_frontend_dependencies": leaks, "native_package_names": len(packages),
              "native_graph_contains_gpui": "gpui" in packages, "native_webview_dependencies": blocked}
    print(json.dumps(result, indent=2))
    return int(bool(leaks or blocked or "gpui" not in packages))

if __name__ == "__main__":
    sys.exit(main())
