#!/usr/bin/env python3
"""Stage NuvioDesktop's native runtime libraries for local development.

Locates libmpv (libmpv-2.dll / libmpv.2.dylib / libmpv.so.2) and the P2P engine
(nuvio_engine.dll / .dylib / .so) inside a NuvioDesktop checkout and copies them into
target/test-natives/ for the shared Rust integration tests. This staging step is optional.

The NuvioDesktop checkout is only read, never modified.

Usage:
    python tools/dev-stage-natives.py [--repo PATH] [--dest DIR] [--print-only]
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import platform
import shutil
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
DEFAULT_DEST = ROOT / "target" / "test-natives"

NATIVE_ROOT = Path("composeApp") / "src" / "desktopMain" / "native"

# (platform dir, file name, sub-directories searched in order)
NATIVES = {
    "Windows": [
        ("libmpv", "windows", "libmpv-2.dll", ("runtime", "")),
        ("nuvio_engine", "windows", "nuvio_engine.dll", ("engine", "")),
    ],
    "Darwin": [
        ("libmpv", "macos", "libmpv.2.dylib", ("runtime", "")),
        ("nuvio_engine", "macos", "libnuvio_engine.dylib", ("engine", "")),
    ],
    "Linux": [
        ("libmpv", "linux", "libmpv.so.2", ("runtime", "")),
        ("nuvio_engine", "linux", "libnuvio_engine.so", ("engine", "")),
    ],
}


def default_repo() -> Path:
    env = os.environ.get("NUVIO_DESKTOP_REPO")
    if env:
        return Path(env)
    return ROOT.parent / "NuvioDesktop"


def locate(repo: Path, platform_dir: str, file_name: str, sub_dirs: tuple[str, ...]) -> Path | None:
    base = repo / NATIVE_ROOT / platform_dir
    for sub in sub_dirs:
        candidate = (base / sub / file_name) if sub else (base / file_name)
        if candidate.is_file():
            return candidate
    matches = sorted(base.rglob(file_name)) if base.is_dir() else []
    return matches[0] if matches else None


def up_to_date(source: Path, target: Path) -> bool:
    if not target.is_file():
        return False
    src, dst = source.stat(), target.stat()
    return src.st_size == dst.st_size and int(src.st_mtime) <= int(dst.st_mtime)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--repo", type=Path, default=default_repo(), help="NuvioDesktop checkout (read-only)")
    parser.add_argument("--dest", type=Path, default=DEFAULT_DEST, help="staging directory")
    parser.add_argument("--print-only", action="store_true", help="only print the located paths")
    args = parser.parse_args()

    system = platform.system()
    entries = NATIVES.get(system)
    if not entries:
        raise SystemExit(f"unsupported host platform: {system}")

    missing = 0
    pin_path = ROOT / "tools" / "nuvio-engine-pin.json"
    pin = json.loads(pin_path.read_text()) if pin_path.is_file() else None
    platform_keys = {"Windows": "windows", "Darwin": "macos", "Linux": "linux"}
    for key, platform_dir, file_name, sub_dirs in entries:
        source = locate(args.repo, platform_dir, file_name, sub_dirs)
        if source is None:
            print(f"{key}: NOT FOUND ({file_name} under {args.repo / NATIVE_ROOT / platform_dir})")
            missing += 1
            continue
        if args.print_only:
            print(f"{key}: {source}")
            continue
        if key == "nuvio_engine" and pin is not None:
            expected = pin["files"][platform_keys[platform.system()]]["sha256"]
            actual = hashlib.sha256(source.read_bytes()).hexdigest()
            if actual != expected:
                print(f"{key}: SHA-256 mismatch (expected engine {pin['version']} {expected}, got {actual}); update the NuvioDesktop checkout first")
                missing += 1
                continue
        args.dest.mkdir(parents=True, exist_ok=True)
        target = args.dest / file_name
        if up_to_date(source, target):
            print(f"{key}: up to date -> {target}")
        else:
            shutil.copy2(source, target)
            print(f"{key}: staged {source} -> {target}")
    return 1 if missing else 0


if __name__ == "__main__":
    sys.exit(main())
