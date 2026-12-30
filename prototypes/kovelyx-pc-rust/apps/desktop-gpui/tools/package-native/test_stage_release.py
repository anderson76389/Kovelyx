import hashlib
import json
from pathlib import Path
import tempfile
import unittest

from stage_release import stage


class StageReleaseTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.out = self.root / "staged"

    def artifact(self, name, payload=b"synthetic installer"):
        file = self.root / name
        file.write_bytes(payload)
        return file

    def test_manifest_matches_staged_bytes_and_platforms(self):
        linux = self.artifact("kovelyx-essai_1.2.3-beta.1_amd64.deb")
        win = self.artifact("Kovelyx-Essai-1.2.3-beta.1-x64-Setup.exe", b"windows")
        mac = self.artifact("Kovelyx-Essai-1.2.3-beta.1-universal.dmg", b"mac")
        stage([mac, win, linux], self.out, "1.2.3-beta.1")
        manifest = json.loads((self.out / "gpui-release.json").read_text(encoding="utf-8"))
        self.assertEqual(manifest["product"], "kovelyx-essai")
        self.assertEqual(manifest["version"], "1.2.3-beta.1")
        self.assertEqual(manifest["authorization"], "local-staging-only")
        self.assertEqual([a["platform"] for a in manifest["artifacts"]], ["linux", "macos", "windows"])
        checksum_lines = (self.out / "SHA256SUMS").read_text(encoding="utf-8").splitlines()
        for row in manifest["artifacts"]:
            written = (self.out / row["file"]).read_bytes()
            self.assertEqual(written, (self.root / row["file"]).read_bytes())
            self.assertEqual(row["bytes"], len(written))
            self.assertEqual(row["sha256"], hashlib.sha256(written).hexdigest())
            self.assertIn(f"{row['sha256']}  {row['file']}", checksum_lines)

    def test_every_format_of_a_platform_is_listed_by_itself(self):
        v = "1.2.3-beta.1"
        names = [f"kovelyx-essai_{v}_amd64.deb", f"kovelyx-essai-{v}.x86_64.rpm", f"Kovelyx-Essai-{v}-x86_64.AppImage",
                 f"Kovelyx-Essai-{v}-x86_64.AppImage.zsync", f"Kovelyx-Essai-{v}-x86_64.flatpak",
                 f"Kovelyx-Essai-{v}-arm64.dmg", f"Kovelyx-Essai-{v}-x86_64.dmg"]
        stage([self.artifact(name) for name in names], self.out, v)
        rows = json.loads((self.out / "gpui-release.json").read_text(encoding="utf-8"))["artifacts"]
        self.assertEqual({row["file"] for row in rows}, set(names))
        self.assertEqual([(row["platform"], row["arch"], row["format"]) for row in rows], [
            ("linux", "amd64", form) for form in ("appimage", "appimage-zsync", "deb", "flatpak", "rpm")
        ] + [("macos", "arm64", "dmg"), ("macos", "x86_64", "dmg")])

    def test_rejects_tauri_wrong_version_empty_duplicates_and_clobber(self):
        tauri = self.artifact("NuvioDesktop-rs_1.2.3_amd64.deb")
        wrong = self.artifact("kovelyx-essai_1.2.4_amd64.deb")
        empty = self.artifact("Kovelyx-Essai-1.2.3-universal.dmg", b"")
        linux = self.artifact("kovelyx-essai_1.2.3_amd64.deb")
        for sources in ([tauri], [wrong], [empty], [linux, linux]):
            with self.assertRaises(ValueError):
                stage(sources, self.out, "1.2.3")
            self.assertFalse(self.out.exists())
        self.out.mkdir()
        with self.assertRaises(ValueError):
            stage([linux], self.out, "1.2.3")
        self.assertEqual(list(self.out.iterdir()), [])


    def test_rejects_artifact_symlinks(self):
        linux = self.artifact("kovelyx-essai_1.2.3_amd64.deb")
        alias = self.root / "Kovelyx-Essai-1.2.3-x64-Setup.exe"
        try:
            alias.symlink_to(linux)
        except (NotImplementedError, OSError):
            self.skipTest("Symlink creation unavailable on this host.")
        with self.assertRaises(ValueError):
            stage([alias], self.out, "1.2.3")


if __name__ == "__main__":
    unittest.main()
