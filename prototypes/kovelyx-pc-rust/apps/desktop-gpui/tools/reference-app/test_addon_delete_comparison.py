import importlib.util
from pathlib import Path
import tempfile
import unittest
from PIL import Image
spec=importlib.util.spec_from_file_location("check",Path(__file__).with_name("compare-addon-delete.py"))
check=importlib.util.module_from_spec(spec)
spec.loader.exec_module(check)
root = Path(__file__).resolve().parents[4] / "docs/gpui/native-addon-delete-reference/release"

class PairedGate(unittest.TestCase):
    def setUp(self):
        self.release=check.stages(root,"addons-delete")
        self.base=check.measure(self.release)
    def test_pinned_structural_baseline(self):
        check.check_pins(root)
        self.assertEqual(len(self.base),5)
        self.assertEqual(check.strict(self.base,self.base),[])
    def test_missing_open_and_dismissal(self):
        with self.assertRaisesRegex(ValueError,"missing actual modal scrim"):
            check.measure({**self.release,"open":self.release["before"]})
        with self.assertRaisesRegex(ValueError,"did not restore"):
            check.measure({**self.release,"dismissed":self.release["open"]})
    def test_real_four_pixel_move(self):
        opening=self.release["open"].copy()
        button=opening.crop((516,442,773,492))
        opening.paste((26,26,26),(516,442,778,492))
        opening.paste(button,(520,442))
        changed=check.measure({**self.release,"open":opening})
        self.assertEqual(len(check.strict(self.base,changed)),1)
        self.assertTrue(check.strict(self.base,changed)[0].startswith("destructiveFill:"))
    def test_original_substitution(self):
        with tempfile.TemporaryDirectory() as out:
            out=Path(out)
            (out/"RAW-REFERENCE-SHA256SUMS").write_bytes((root/"RAW-REFERENCE-SHA256SUMS").read_bytes())
            with Image.new("RGB",check.SIZE) as flat:
                flat.save(out/"addons-delete-before.png")
            with self.assertRaisesRegex(ValueError,"reference checksum mismatch"):
                check.check_pins(out)
if __name__=="__main__":
    unittest.main()
