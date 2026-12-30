"""Tests without a network: what is fetched is made up here."""
import hashlib
import importlib.util
import io
from pathlib import Path
import re
import tarfile
import tempfile
import unittest
from unittest.mock import patch
import zipfile

spec = importlib.util.spec_from_file_location("windows_runtime", Path(__file__).with_name("stage_windows_runtime.py"))
mod = importlib.util.module_from_spec(spec)
spec.loader.exec_module(mod)


def digest(data):
    return hashlib.sha256(data).hexdigest()


class Staging(unittest.TestCase):
    def setUp(self):
        self.base = Path(self.enterContext(tempfile.TemporaryDirectory()))
        speech = io.BytesIO()
        with tarfile.open(fileobj=speech, mode="w:bz2") as bundle:
            for name in [f"sherpa/lib/{dll}" for dll in mod.SPEECH] + ["sherpa/lib/more.lib", "sherpa/bin/tool.exe"]:
                entry = tarfile.TarInfo(name)
                entry.size = 3
                bundle.addfile(entry, io.BytesIO(b"dll"))
        archive = self.base / "made.zip"
        with zipfile.ZipFile(archive, "w") as bundle:
            bundle.writestr("nsis-0/makensis.exe", b"tool")
            bundle.writestr("nsis-0/Include/x64.nsh", b"text")
        self.web = {"mpv": b"mpv", "engine": b"engine", "usenet": b"usenet", "nsis": archive.read_bytes(),
                    "speech": speech.getvalue()}
        self.pins = {
            name: (key, digest(self.web[key]), len(self.web[key]))
            for name, key in (("libmpv-2.dll", "mpv"), ("binaries/nuvio_engine.dll", "engine"),
                              ("binaries/nuvio-usenet.exe", "usenet"), ("nsis.zip", "nsis"),
                              ("speech.tar.bz2", "speech"))
        }

    def stage(self, copies=(), fetch=None):
        with patch.object(mod, "pins", lambda root: self.pins), \
                patch.object(mod, "fetch", fetch or self.web.__getitem__):
            mod.stage(self.base / "out", copies)
        return self.base / "out"

    def test_every_file_has_its_place(self):
        out = self.stage()
        self.assertEqual((out / "libmpv-2.dll").read_bytes(), b"mpv")
        self.assertEqual((out / "binaries/nuvio-usenet.exe").read_bytes(), b"usenet")
        self.assertEqual((out / "nsis/Include/x64.nsh").read_bytes(), b"text")
        self.assertEqual({p.name for p in (out / "audiosync-runtime").iterdir()}, set(mod.SPEECH))
        self.assertTrue((out / "licenses/audio_sync_NOTICE.md").is_file())
        self.assertFalse((out / "nsis.zip").exists() or (out / "speech.tar.bz2").exists())

    def test_another_file_is_refused_and_nothing_is_left(self):
        with self.assertRaisesRegex(ValueError, "libmpv-2.dll is not the pinned file"):
            self.stage(fetch=lambda url: b"MPV" if url == "mpv" else self.web[url])
        with self.assertRaisesRegex(ValueError, "4 bytes instead of 3"):
            self.stage(fetch=lambda url: b"mpv2" if url == "mpv" else self.web[url])
        self.assertFalse((self.base / "out").exists())

    def test_a_copy_is_used_only_when_it_is_the_same_file(self):
        copies = self.base / "copies"
        copies.mkdir()
        (copies / "libmpv-2.dll").write_bytes(b"mpv")
        (copies / "nuvio_engine.dll").write_bytes(b"older")
        asked = []
        out = self.stage([copies], lambda url: asked.append(url) or self.web[url])
        self.assertNotIn("mpv", asked)
        self.assertIn("engine", asked)
        self.assertEqual((out / "binaries/nuvio_engine.dll").read_bytes(), b"engine")

    def test_the_real_pins_are_complete(self):
        for name, (url, expected, _) in mod.pins().items():
            self.assertTrue(url.startswith("https://"), name)
            self.assertRegex(expected, "^[0-9a-f]{64}$")

    def test_the_libraries_for_speech_are_those_the_player_is_built_for(self):
        source = (mod.ROOT / "crates/nuvio-player/src/audiosync/sherpa.rs").read_text(encoding="utf-8")
        url, expected, _ = mod.pins()["speech.tar.bz2"]
        version = re.search(r'const RUNTIME_VERSION: &str =\s*"([^"]+)"', source)[1]
        self.assertIn(f"/download/v{version}/sherpa-onnx-v{version}-", url)
        self.assertEqual(re.search(r'const WINDOWS_RUNTIME_URL: &str =\s*"([^"]+)"', source)[1], url)
        self.assertEqual(re.search(r'const WINDOWS_RUNTIME_SHA256: &str =\s*"([^"]+)"', source)[1], expected)

    def test_an_archive_without_a_library_is_refused(self):
        empty = io.BytesIO()
        with tarfile.open(fileobj=empty, mode="w:bz2"):
            pass
        with self.assertRaisesRegex(ValueError, "The archive for speech lacks onnxruntime.dll"):
            mod.speech_libraries(empty.getvalue())


if __name__ == "__main__":
    unittest.main()
