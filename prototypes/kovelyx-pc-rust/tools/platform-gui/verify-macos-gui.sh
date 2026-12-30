#!/usr/bin/env bash
# Run only on a fresh isolated GitHub macOS runner, with a program for its own processor.
set -euo pipefail
[[ "${GITHUB_ACTIONS:-}" == true && "${GITHUB_REPOSITORY:-}" == haaihond/NuvioDesktop-rs ]]
[[ "${RUNNER_ENVIRONMENT:-}" == github-hosted ]]
[[ "${RUNNER_OS:-}" == macOS ]]
arch="$(uname -m)"
[[ "${RUNNER_ARCH:-}/$arch" == ARM64/arm64 || "${RUNNER_ARCH:-}/$arch" == X64/x86_64 ]]
[[ $# == 2 && "$2" =~ ^[0-9a-f]{64}$ ]]
: "${RUNNER_TEMP:?runner scratch required}"
[[ -x /usr/bin/sandbox-exec && -x /usr/bin/xcrun ]]
helper="$(cd "$(dirname "$0")" && pwd)"
binary="$(python3 - "$1" <<'PY'
import os, sys
from pathlib import Path
bundle = Path(sys.argv[1])
assert bundle.is_absolute() and bundle.suffix == ".app"
assert bundle.resolve().is_relative_to(Path(os.environ["RUNNER_TEMP"]).resolve())
binary = bundle / "Contents/MacOS/Kovelyx-Essai"
assert bundle.is_dir() and not bundle.is_symlink() and binary.is_file() and not binary.is_symlink()
assert binary.resolve() == binary and os.access(binary, os.X_OK)
print(binary)
PY
)"
[[ "$(shasum -a 256 "$binary" | awk '{print $1}')" == "$2" ]]
[[ "$(lipo -archs "$binary")" == "$arch" ]]
base="$(mktemp -d "$RUNNER_TEMP/nuvio-mac-gui.XXXXXXXX")"
base="$(cd "$base" && pwd -P)"
root="$base/app-private"
mkdir -p "$root"/{home,tmp,data,cache,config,state} "$base/forbidden"
chmod 700 "$base" "$root" "$root"/{home,tmp,data,cache,config,state}
profile="$base/app.sb"
# Restrict every direct network operation (including loopback), and writes outside the
# private directory. AppKit/Quartz WindowServer IPC remains available via standard Mach.
# If legacy seatbelt is unavailable or causes app launch to fail, report failure.
python3 - "$root" "$profile" "$binary" "$base/forbidden" <<'PY'
from pathlib import Path
import sys
root, profile, binary, forbidden = sys.argv[1:]
home = str(Path.home().resolve())
bundle = str(Path(binary).parent.parent.parent)
def path(value):
    assert value.startswith("/") and not any(x in value for x in ('"', '\\', '\n', '\r'))
    return '"' + value + '"'
assert root != home and bundle != home and root != bundle
Path(profile).write_text(
    '(version 1)\n(allow default)\n(deny network*)\n'
    '(deny file-read* (subpath ' + path(home) + '))\n'
    '(deny file-read* (subpath ' + path(forbidden) + '))\n'
    '(allow file-read* (subpath ' + path(bundle) + '))\n'
    '(allow file-read* (subpath ' + path(root) + '))\n'
    '(deny file-write*)\n(allow file-write* (subpath ' + path(root) + '))\n'
    '(allow file-write* (literal "/dev/null"))\n')
PY
python3 "$helper/check-sandbox.py" "$profile" "$root" "$base/forbidden"
xcrun swiftc -framework AppKit -framework CoreGraphics "$helper/observe.swift" -o "$base/observer"
"$base/observer" "$binary" "$profile" "$root"
[[ "$(shasum -a 256 "$binary" | awk '{print $1}')" == "$2" ]]
