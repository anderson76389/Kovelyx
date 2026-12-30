"""Tests without a network: what is fetched is made up here."""
import hashlib
import io
import os
from pathlib import Path
import re
import tarfile
import tempfile
import unittest
from unittest.mock import patch
import zipfile

import stage_macos_runtime as mod


def speech(names):
    data = io.BytesIO()
    with tarfile.open(fileobj=data, mode="w:bz2") as bundle:
        for name in names:
            entry = tarfile.TarInfo(f"sherpa/lib/{name}")
            entry.size = 2
            bundle.addfile(entry, io.BytesIO(b"so"))
    return data.getvalue()


def wheel(names):
    data = io.BytesIO()
    with zipfile.ZipFile(data, "w") as bundle:
        for name in names:
            bundle.writestr(f"imageio_ffmpeg/binaries/{name}", b"program")
    return data.getvalue()


class Staging(unittest.TestCase):
    def setUp(self):
        self.base = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.web = {name: name.encode() for name in mod.pins("arm64")}
        self.web["speech.tar.bz2"] = speech(mod.SPEECH + ("libsherpa-onnx-cxx-api.dylib",))
        self.web["ffmpeg.whl"] = wheel(["README.md", "ffmpeg-macos-aarch64-v9.0"])

    def stage(self):
        pins = {name: (name, hashlib.sha256(data).hexdigest(), len(data)) for name, data in self.web.items()}
        with patch.object(mod, "pins", lambda arch, root: pins), \
                patch("stage_windows_runtime.fetch", self.web.__getitem__):
            mod.stage("arm64", self.base / "out")
        return self.base / "out"

    def test_every_file_has_its_place(self):
        out = self.stage()
        self.assertEqual((out / "player/libmpv.2.dylib").read_bytes(), b"player/libmpv.2.dylib")
        self.assertEqual((out / "binaries/nuvio-usenet").read_bytes(), b"binaries/nuvio-usenet")
        self.assertEqual({path.name for path in (out / "audiosync-runtime").iterdir()}, set(mod.SPEECH))
        self.assertEqual((out / "tools/ffmpeg").read_bytes(), b"program")
        self.assertTrue((out / "licenses/audio_sync_NOTICE.md").is_file())
        if os.name == "posix":
            self.assertEqual((out / "binaries/nuvio-usenet").stat().st_mode & 0o777, 0o755)
            self.assertEqual((out / "player/libmpv.2.dylib").stat().st_mode & 0o777, 0o644)

    def test_what_is_not_as_expected_is_refused_and_nothing_is_left(self):
        whole = self.web["speech.tar.bz2"]
        self.web["speech.tar.bz2"] = speech(["libonnxruntime.dylib"])
        with self.assertRaisesRegex(ValueError, "lacks libsherpa-onnx-c-api.dylib"):
            self.stage()
        self.web["speech.tar.bz2"], self.web["ffmpeg.whl"] = whole, wheel(["README.md"])
        with self.assertRaisesRegex(ValueError, "one FFmpeg program"):
            self.stage()
        self.assertFalse((self.base / "out").exists())

    def test_the_pins_are_whole_for_both_kinds_of_mac(self):
        for arch in ("arm64", "x86_64"):
            pins = mod.pins(arch)
            for name, (url, digest, size) in pins.items():
                self.assertRegex(url, r"^https://(github\.com|raw\.githubusercontent\.com|media\.githubusercontent\.com"
                                      r"|files\.pythonhosted\.org)/[^/]+/[^/]+/", name)
                self.assertIsNotNone(re.fullmatch(r"[0-9a-f]{64}", digest), name)
                self.assertTrue(size is None or size > 0, name)
            # The same libmpv as in the pin of the desktop app.
            pin = mod.json.loads((mod.ROOT / "tools/nuvio-libmpv-pin.json").read_text(encoding="utf-8"))
            self.assertEqual(pins["player/libmpv.2.dylib"][1], pin["files"][f"macos-{arch}"]["sha256"])


if __name__ == "__main__":
    unittest.main()
