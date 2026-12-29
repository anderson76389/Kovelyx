import importlib.util
from pathlib import Path
import shutil
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]
SPEC = importlib.util.spec_from_file_location("vendor_media3", ROOT / "scripts" / "vendor-media3.py")
vendor = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(vendor)


class VendoredMedia3Test(unittest.TestCase):
    def test_exoplayer_and_its_sources_stay_in_the_repository(self):
        self.assertEqual([], vendor.problems(vendor.catalog_version()))

    def test_a_missing_or_altered_file_is_reported(self):
        version = vendor.catalog_version()
        with tempfile.TemporaryDirectory() as directory:
            copy = Path(directory) / "maven"
            shutil.copytree(vendor.REPOSITORY, copy)
            files = list(vendor.expected_files(version))
            (copy / files[0]).unlink()
            (copy / files[1]).write_bytes(b"altered")
            self.assertEqual([f"absent : {files[0]}", f"empreinte différente : {files[1]}"],
                             vendor.problems(version, copy))

    def test_android_apps_never_ask_google_for_media3(self):
        for app in ("tv", "mobile"):
            settings = (ROOT / "apps" / app / "settings.gradle.kts").read_text(encoding="utf-8")
            block = settings[settings.index("exclusiveContent {"):]
            self.assertIn("../../third_party/maven", block)
            self.assertIn('includeGroup("androidx.media3")', block)


if __name__ == "__main__":
    unittest.main()
