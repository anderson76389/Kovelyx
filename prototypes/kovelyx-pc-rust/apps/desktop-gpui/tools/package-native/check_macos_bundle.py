#!/usr/bin/env python3
"""Load the player and the engines of a macOS app from where the app looks for them, and see that each answers.

It opens no window and plays nothing. The Usenet engine listens on a loopback port until its input is closed.
"""
import ctypes
import json
import os
from pathlib import Path
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[4]
SPEECH = "1.13.8"


def images():
    """The files that the loader has in this process."""
    system = ctypes.CDLL(None)
    system._dyld_get_image_name.restype = ctypes.c_char_p
    return {system._dyld_get_image_name(i).decode() for i in range(system._dyld_image_count())}


def load(path):
    return ctypes.CDLL(str(path), mode=os.RTLD_NOW)


def player(folder):
    mpv = load(folder / "libmpv.2.dylib")
    mpv.mpv_create.restype = ctypes.c_void_p
    mpv.mpv_initialize.argtypes = mpv.mpv_terminate_destroy.argtypes = [ctypes.c_void_p]
    mpv.mpv_get_property_string.argtypes = [ctypes.c_void_p, ctypes.c_char_p]
    mpv.mpv_get_property_string.restype = ctypes.c_char_p
    handle = mpv.mpv_create()
    assert handle and mpv.mpv_initialize(handle) == 0, "libmpv does not start"
    version = mpv.mpv_get_property_string(handle, b"mpv-version").decode()
    mpv.mpv_terminate_destroy(handle)
    return version


def torrents(folder):
    engine = load(folder / "libnuvio_engine.dylib")
    expected = json.loads((ROOT / "tools/nuvio-engine-pin.json").read_text(encoding="utf-8"))["apiVersion"]
    found = engine.nuvio_engine_api_version()
    assert found == expected, f"The torrent engine has API {found} instead of {expected}"
    return f"API {found}"


def speech(folder):
    load(folder / "libonnxruntime.dylib")
    library = load(folder / "libsherpa-onnx-c-api.dylib")
    library.SherpaOnnxGetVersionStr.restype = ctypes.c_char_p
    found = library.SherpaOnnxGetVersionStr().decode()
    assert found == SPEECH, f"sherpa-onnx {found} instead of {SPEECH}"
    return found


def usenet(folder):
    with subprocess.Popen([folder / "nuvio-usenet"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True) as run:
        run.stdin.write(json.dumps({"token": "0" * 64}) + "\n")
        run.stdin.flush()
        ready = json.loads(run.stdout.readline())
        run.stdin.close()
        assert run.wait(timeout=20) == 0, "The Usenet engine did not end by itself"
    assert ready["protocol"] == 1 and 0 < ready["port"] < 65536, f"Unexpected answer: {ready}"
    return f"protocol {ready['protocol']}"


def main():
    contents = Path(sys.argv[1]).resolve(strict=True) / "Contents"
    before = images()
    for name, check, place in (("libmpv", player, "MacOS"), ("Torrents", torrents, "Resources/binaries"),
                               ("Speech", speech, "MacOS/audiosync-runtime"),
                               ("Usenet", usenet, "Resources/binaries")):
        print(f"{name}: {check(contents / place)}", flush=True)
    own = (str(contents) + "/", "/usr/lib/", "/System/")
    # Python's own modules are the .so files.
    foreign = sorted(name for name in images() - before if not name.startswith(own) and not name.endswith(".so"))
    assert not foreign, f"Loaded from outside the app: {foreign}"


if __name__ == "__main__":
    main()
