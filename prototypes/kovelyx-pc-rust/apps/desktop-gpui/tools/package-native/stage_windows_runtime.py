#!/usr/bin/env python3
"""Collect what a Windows package needs besides the program, each file checked against its pin.

Fetches libmpv and the torrent engine from the desktop app's repository, the Usenet engine and the
libraries for speech from their releases, and NSIS from the mirror the Tauri bundler uses. `tools/*-pin.json` and `windows-runtime.json`
have the sizes and hashes; anything else is refused. It signs in nowhere and publishes nothing.
"""
import argparse
import hashlib
import io
import json
from pathlib import Path
import shutil
import sys
import tarfile
import time
import urllib.request
import zipfile

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[3]
LIMIT = 200 * 1024 * 1024
SPEECH = ("sherpa-onnx-c-api.dll", "onnxruntime.dll", "onnxruntime_providers_shared.dll")


def pins(root=ROOT):
    """What to fetch: its place in the output, address, hash and, where the pin has one, size."""
    def load(path):
        return json.loads(path.read_text(encoding="utf-8"))

    own = load(HERE / "windows-runtime.json")
    mpv = load(root / "tools/nuvio-libmpv-pin.json")["files"]["windows"]
    engine = load(root / "tools/nuvio-engine-pin.json")["files"]["windows"]
    usenet = load(root / "tools/usenet-engine-pin.json")
    source = f"{own['desktop']['repository']}/{own['desktop']['commit']}"
    return {
        # Kept in Git LFS, which the plain address of the repository does not resolve.
        "libmpv-2.dll": (f"https://media.githubusercontent.com/media/{source}/{mpv['path']}",
                         mpv["sha256"], mpv["size"]),
        "binaries/nuvio_engine.dll": (f"https://raw.githubusercontent.com/{source}/{engine['path']}",
                                      engine["sha256"], engine["size"]),
        "binaries/nuvio-usenet.exe": (f"{usenet['downloadBaseUrl']}/nuvio-usenet-windows-x64.exe",
                                      usenet["sha256"]["windows-x64"], None),
        "speech.tar.bz2": (own["speech"]["url"], own["speech"]["sha256"], None),
        "nsis.zip": (own["nsis"]["url"], own["nsis"]["sha256"], own["nsis"]["size"]),
    }


def check(data, name, expected, size):
    if size is not None and len(data) != size:
        raise ValueError(f"{name} has {len(data)} bytes instead of {size}.")
    found = hashlib.sha256(data).hexdigest()
    if found != expected:
        raise ValueError(f"{name} is not the pinned file: SHA-256 {found} instead of {expected}.")
    return data


def fetch(url):
    request = urllib.request.Request(url, headers={"User-Agent": "nuvio-gpui-package/1"})
    for turn in range(3):
        try:
            with urllib.request.urlopen(request, timeout=120) as answer:
                data = answer.read(LIMIT + 1)
            if len(data) > LIMIT:
                raise ValueError(f"The answer of {url} is too large.")
            return data
        except OSError as error:
            if turn == 2:
                raise ValueError(f"Could not fetch {url}: {error}") from None
            time.sleep(5 * (turn + 1))


def obtain(name, pin, copies):
    """The file from a folder that has it already, or else from its address."""
    url, expected, size = pin
    for folder in copies:
        path = folder / Path(name).name
        if path.is_file():
            data = path.read_bytes()
            if hashlib.sha256(data).hexdigest() == expected:
                return data
    return check(fetch(url), name, expected, size)


def speech_libraries(data, names=SPEECH):
    """The libraries for speech that the app loads, out of their archive."""
    found = {}
    with tarfile.open(fileobj=io.BytesIO(data), mode="r:bz2") as bundle:
        for entry in bundle:
            name = Path(entry.name).name
            if entry.isfile() and name in names and Path(entry.name).parent.name == "lib":
                found[name] = bundle.extractfile(entry).read()
    if missing := set(names) - found.keys():
        raise ValueError(f"The archive for speech lacks {', '.join(sorted(missing))}.")
    return {f"audiosync-runtime/{name}": found[name] for name in names}


def unpack(data, target):
    """The archive's one folder as `target`."""
    with zipfile.ZipFile(io.BytesIO(data)) as bundle:
        for entry in bundle.infolist():
            parts = Path(entry.filename.replace("\\", "/")).parts
            if entry.is_dir():
                continue
            if len(parts) < 2 or ".." in parts or Path(entry.filename).is_absolute():
                raise ValueError(f"Unexpected path in an archive: {entry.filename}")
            place = target.joinpath(*parts[1:])
            place.parent.mkdir(parents=True, exist_ok=True)
            place.write_bytes(bundle.read(entry))


def stage(output, copies=(), root=ROOT):
    if output.exists():
        raise ValueError("Output directory already exists.")
    files = {name: obtain(name, pin, copies) for name, pin in pins(root).items()}
    tool = files.pop("nsis.zip")
    files.update(speech_libraries(files.pop("speech.tar.bz2")))
    output.mkdir(parents=True)
    for name, data in files.items():
        path = output / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(data)
        print(f"{name}: {len(data)} bytes, as pinned")
    unpack(tool, output / "nsis")
    shutil.copytree(root / "licenses", output / "licenses")


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--output", required=True, type=Path, help="New folder for the files.")
    parser.add_argument("--copies", action="append", type=Path, default=[],
                        help="A folder that may have some of the files already; they are checked as well.")
    a = parser.parse_args()
    try:
        stage(a.output, a.copies)
    except (OSError, ValueError, KeyError, tarfile.TarError, zipfile.BadZipFile) as error:
        print(f"error: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
