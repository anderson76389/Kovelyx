import importlib.util
from pathlib import Path
import re
import tempfile
import unittest

spec = importlib.util.spec_from_file_location(
    "bridge", Path(__file__).resolve().parents[1] / "publish-tv-legacy-bridge.py")
bridge = importlib.util.module_from_spec(spec)
spec.loader.exec_module(bridge)


class TvLegacyBridgeTests(unittest.TestCase):
    def release(self, **changes):
        assets = [dict(name=n, state="uploaded", digest="sha256:abc") for n in sorted(bridge.expected_assets())]
        return dict(draft=False, prerelease=False, assets=assets) | changes

    def test_names_match_what_stranded_tvs_look_for(self):
        self.assertTrue(bridge.BRIDGE_TAG.startswith("tv-v"))
        for name in bridge.expected_assets():
            self.assertTrue(name.startswith("Kovelyx-TV-"))

    def test_phones_and_pcs_cannot_read_the_bridge_as_a_version(self):
        version = re.compile(r"v?\d+\.\d+\.\d+.*")
        self.assertIsNone(version.fullmatch(bridge.BRIDGE_TAG))
        self.assertIsNone(version.fullmatch(bridge.TITLE))
        # Ces mots feraient passer le relais pour une préversion, ignorée sur le canal stable.
        self.assertIsNone(re.search(r"\b(alpha|beta|rc|preview)\b", bridge.TITLE, re.IGNORECASE))

    def test_requires_same_signer_and_newer_version(self):
        old, new = (101167, "1.1.1167", ["cert"]), (101405, "1.1.1405", ["cert"])
        bridge.verify_can_replace(old, new)
        for wrong in ((101405, "1.1.1405", ["autre"]), (101167, "1.1.1405", ["cert"]), (101406, "1.1.1406", ["cert"])):
            with self.assertRaises(RuntimeError):
                bridge.verify_can_replace(old, wrong)

    def test_apk_is_unchanged_and_checksum_names_the_new_file(self):
        with tempfile.TemporaryDirectory() as directory:
            folder = Path(directory)
            source = folder / bridge.apk_name(bridge.SOURCE_TAG)
            source.write_bytes(b"PK contenu")
            before = bridge.digest(source)
            target = bridge.prepare(source, folder)
            self.assertEqual(before, bridge.digest(target))
            self.assertEqual(f"{before}  {target.name}\n", (folder / (target.name + ".sha256")).read_text())

    def test_incomplete_or_different_release_is_refused(self):
        bridge.verify_published(self.release(), "abc", draft=False)
        for wrong in (None, self.release(draft=True), self.release(prerelease=True), self.release(assets=[])):
            with self.assertRaises(RuntimeError):
                bridge.verify_published(wrong, "abc", draft=False)
        with self.assertRaises(RuntimeError):
            bridge.verify_published(self.release(), "autre", draft=False)


if __name__ == "__main__":
    unittest.main()
