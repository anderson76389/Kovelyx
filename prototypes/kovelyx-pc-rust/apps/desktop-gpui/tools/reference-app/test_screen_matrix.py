"""Failure-mode tests for the raw release comparison gate; never substitute for a fresh capture."""
import math
import runpy
import tempfile
import unittest
from pathlib import Path
from PIL import Image

gate = runpy.run_path(str(Path(__file__).with_name("check-screen-matrix.py")))
cases = gate["CASES"]

def metrics(case, deltas):
    return {"boxes": {k: {"native_minus_reference_px": v} for k,v in deltas.items()},
            case.metric: 0.01}

class ScreenGateTests(unittest.TestCase):
    def test_missing_and_damaged_images(self):
        with tempfile.TemporaryDirectory() as tmp:
            p = Path(tmp) / "raw.png"
            with self.assertRaises(ValueError):
                gate["png_hash"](p)
            p.write_bytes(b"not an image")
            with self.assertRaises(OSError):
                gate["png_hash"](p)
            Image.new("RGB", (4, 4)).save(p, "PNG")
            self.assertEqual(len(gate["png_hash"](p)), 64)

    def test_missing_and_shifted_edges(self):
        case = cases[1]
        rows = {k: [0]*4 for k in gate["ANCHORS"][case.name]}
        with self.assertRaises(ValueError):
            gate["assess"](case, metrics(case, {}))
        renamed = dict(rows)
        renamed["wrong-anchor"] = renamed.pop("genre-chip-fill")
        with self.assertRaises(ValueError):
            gate["assess"](case, metrics(case, renamed))
        rows["genre-chip-fill"] = None
        with self.assertRaises(ValueError):
            gate["assess"](case, metrics(case, rows))
        rows["genre-chip-fill"] = [0, 0, 3, 0]
        self.assertTrue(gate["assess"](case, metrics(case, rows))["failures"])

    def test_only_documented_ink_exceptions(self):
        case = cases[-1]
        rows = {"settings-header-ink": [-5, 0, 1, 0], "search-field-fill": [0]*4}
        self.assertFalse(gate["assess"](case, metrics(case, rows))["failures"])
        rows["search-field-fill"] = [0, 3, 0, 0]
        self.assertTrue(gate["assess"](case, metrics(case, rows))["failures"])

    def test_color_fraction(self):
        case = cases[1]
        data = metrics(case, {k: [0]*4 for k in gate["ANCHORS"][case.name]})
        data[case.metric] = math.nan
        with self.assertRaises(ValueError):
            gate["assess"](case, data)
        data[case.metric] = case.cap + .001
        self.assertTrue(gate["assess"](case, data)["failures"])

if __name__ == "__main__":
    unittest.main()
