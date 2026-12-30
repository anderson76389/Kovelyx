#!/usr/bin/env python3
"""Collect what a macOS package needs besides the program, each file checked against its pin.

Fetches libmpv with its libraries and the torrent engine from the desktop app's repository, and the Usenet engine
and the libraries for speech from their releases. `tools/*-pin.json` and `macos-runtime.json` have the hashes;
anything else is refused. It also fetches an FFmpeg program, which only makes the videos that the checks play. It
signs in nowhere and publishes nothing.
"""
import argparse
import io
import json
from pathlib import Path
import shutil
import sys
import tarfile
import zipfile

from stage_windows_runtime import HERE, ROOT, obtain, speech_libraries

SPEECH = ("libonnxruntime.dylib", "libsherpa-onnx-c-api.dylib")
PROGRAMS = ("binaries/nuvio-usenet", "tools/ffmpeg")


def pins(arch, root=ROOT):
    """What to fetch: its place in the output, address, hash and, where the pin has one, size."""
    def load(path):
        return json.loads(path.read_text(encoding="utf-8"))

    pinned = load(HERE / "macos-runtime.json")
    desktop, own = pinned["desktop"], pinned[arch]
    engine = load(root / "tools/nuvio-engine-pin.json")["files"]["macos"]
    usenet = load(root / "tools/usenet-engine-pin.json")
    target = {"arm64": "macos-arm64", "x86_64": "macos-x64"}[arch]
    source = f"{desktop['repository']}/{desktop['commit']}"
    # Kept in Git LFS, which the plain address of the repository does not resolve.
    player = f"https://media.githubusercontent.com/media/{source}/{desktop['player']}/{arch}"
    return {
        **{f"player/{name}": (f"{player}/{name}", digest, size) for name, (size, digest) in own["player"].items()},
        "binaries/libnuvio_engine.dylib": (f"https://raw.githubusercontent.com/{source}/{engine['path']}",
                                           engine["sha256"], engine["size"]),
        "binaries/nuvio-usenet": (f"{usenet['downloadBaseUrl']}/nuvio-usenet-{target}",
                                  usenet["sha256"][target], None),
        "speech.tar.bz2": (own["speech"]["url"], own["speech"]["sha256"], own["speech"]["size"]),
        "ffmpeg.whl": (own["ffmpeg"]["url"], own["ffmpeg"]["sha256"], own["ffmpeg"]["size"]),
    }


def ffmpeg(data):
    """The one program in the package of imageio-ffmpeg."""
    with zipfile.ZipFile(io.BytesIO(data)) as bundle:
        names = [name for name in bundle.namelist() if name.startswith("imageio_ffmpeg/binaries/ffmpeg-")]
        if len(names) != 1:
            raise ValueError("Expected one FFmpeg program in its package.")
        return bundle.read(names[0])


def stage(arch, output, copies=(), root=ROOT):
    if output.exists():
        raise ValueError("Output directory already exists.")
    files = {name: obtain(name, pin, copies) for name, pin in pins(arch, root).items()}
    files.update(speech_libraries(files.pop("speech.tar.bz2"), SPEECH))
    files["tools/ffmpeg"] = ffmpeg(files.pop("ffmpeg.whl"))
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
    parser.add_argument("--arch", required=True, choices=("arm64", "x86_64"))
    parser.add_argument("--output", required=True, type=Path, help="New folder for the files.")
    parser.add_argument("--copies", action="append", type=Path, default=[],
                        help="A folder that may have some of the files already; they are checked as well.")
    a = parser.parse_args()
    try:
        stage(a.arch, a.output, a.copies)
    except (OSError, ValueError, KeyError, tarfile.TarError, zipfile.BadZipFile) as error:
        print(f"error: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
