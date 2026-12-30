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

import stage_linux_runtime as mod


def archive(names):
    data = io.BytesIO()
    with tarfile.open(fileobj=data, mode="w:bz2") as bundle:
        for name in names:
            entry = tarfile.TarInfo(name)
            entry.size = 2
            bundle.addfile(entry, io.BytesIO(b"so"))
    return data.getvalue()


class Staging(unittest.TestCase):
    def setUp(self):
        self.base = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.web = {name: name.encode() for name in mod.pins()}
        self.web["speech.tar.bz2"] = archive([f"sherpa/lib/{name}" for name in mod.SPEECH] + ["sherpa/lib/more.so"])

    def stage(self):
        pins = {name: (name, hashlib.sha256(data).hexdigest(), len(data)) for name, data in self.web.items()}
        with patch.object(mod, "pins", lambda root: pins), \
                patch("stage_windows_runtime.fetch", self.web.__getitem__):
            mod.stage(self.base / "out")
        return self.base / "out"

    def test_every_file_has_its_place(self):
        out = self.stage()
        self.assertEqual((out / "binaries/libnuvio_engine.so").read_bytes(), b"binaries/libnuvio_engine.so")
        self.assertEqual({path.name for path in (out / "audiosync-runtime").iterdir()}, set(mod.SPEECH))
        self.assertTrue((out / "licenses/audio_sync_NOTICE.md").is_file())
        self.assertFalse((out / "speech.tar.bz2").exists())
        if os.name == "posix":
            self.assertEqual((out / "tools/appimagetool").stat().st_mode & 0o777, 0o755)
            self.assertEqual((out / "binaries/libnuvio_engine.so").stat().st_mode & 0o777, 0o644)

    def test_an_archive_without_a_library_is_refused_and_nothing_is_left(self):
        self.web["speech.tar.bz2"] = archive(["sherpa/lib/libonnxruntime.so"])
        with self.assertRaisesRegex(ValueError, "lacks libsherpa-onnx-c-api.so"):
            self.stage()
        self.assertFalse((self.base / "out").exists())

    def test_the_pins_are_addresses_with_hashes(self):
        for name, (url, digest, size) in mod.pins().items():
            self.assertRegex(url, r"^https://(github\.com|raw\.githubusercontent\.com)/[^/]+/[^/]+/", name)
            self.assertIsNotNone(re.fullmatch(r"[0-9a-f]{64}", digest), name)
            self.assertTrue(size is None or size > 0, name)


if __name__ == "__main__":
    unittest.main()
