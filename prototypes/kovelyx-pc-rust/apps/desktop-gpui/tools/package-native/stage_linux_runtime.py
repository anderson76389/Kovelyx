#!/usr/bin/env python3
"""Collect what a Linux package needs besides the program, each file checked against its pin.

Fetches the torrent engine from the desktop app's repository, the Usenet engine and the libraries for speech from
their releases, and the tool and the runtime that make an AppImage. `tools/*-pin.json` and `linux-runtime.json` have
the sizes and hashes; anything else is refused. libmpv is the system's, or comes from the packages of the computer
that makes the AppImage. It signs in nowhere and publishes nothing.
"""
import argparse
import json
from pathlib import Path
import shutil
import sys
import tarfile

from stage_windows_runtime import HERE, ROOT, obtain, speech_libraries

SPEECH = ("libonnxruntime.so", "libsherpa-onnx-c-api.so")
PROGRAMS = ("binaries/nuvio-usenet", "tools/appimagetool")


def pins(root=ROOT):
    """What to fetch: its place in the output, address, hash and, where the pin has one, size."""
    def load(path):
        return json.loads(path.read_text(encoding="utf-8"))

    own = load(HERE / "linux-runtime.json")
    engine = load(root / "tools/nuvio-engine-pin.json")["files"]["linux"]
    usenet = load(root / "tools/usenet-engine-pin.json")
    source = f"{own['desktop']['repository']}/{own['desktop']['commit']}"
    return {
        "binaries/libnuvio_engine.so": (f"https://raw.githubusercontent.com/{source}/{engine['path']}",
                                        engine["sha256"], engine["size"]),
        "binaries/nuvio-usenet": (f"{usenet['downloadBaseUrl']}/nuvio-usenet-linux-x64",
                                  usenet["sha256"]["linux-x64"], None),
        **{name: (own[key]["url"], own[key]["sha256"], own[key]["size"])
           for name, key in (("speech.tar.bz2", "speech"), ("tools/appimagetool", "appimagetool"),
                             ("tools/appimage-runtime", "appimage-runtime"))},
    }


def stage(output, copies=(), root=ROOT):
    if output.exists():
        raise ValueError("Output directory already exists.")
    files = {name: obtain(name, pin, copies) for name, pin in pins(root).items()}
    files.update(speech_libraries(files.pop("speech.tar.bz2"), SPEECH))
    output.mkdir(parents=True)
    for name, data in files.items():
        path = output / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(data)
        path.chmod(0o755 if name in PROGRAMS else 0o644)
        print(f"{name}: {len(data)} bytes, as pinned")
    shutil.copytree(root / "licenses", output / "licenses")


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--output", required=True, type=Path, help="New folder for the files.")
    parser.add_argument("--copies", action="append", type=Path, default=[],
                        help="A folder that may have some of the files already; they are checked as well.")
    a = parser.parse_args()
    try:
        stage(a.output, a.copies)
    except (OSError, ValueError, KeyError, tarfile.TarError) as error:
        print(f"error: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
