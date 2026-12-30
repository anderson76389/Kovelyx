"""Synthetic perturbations exercise strict checks; never emitted as evidence."""
import importlib.util
import os
from pathlib import Path
import tempfile
import unittest

from PIL import Image

spec=importlib.util.spec_from_file_location("gate",Path(__file__).with_name("check-cw-actions-calibration.py"))
gate=importlib.util.module_from_spec(spec)
spec.loader.exec_module(gate)
ROOT=Path(os.environ.get("CW_CALIBRATION_REFS",Path(__file__).resolve().parents[4]/"docs/gpui/native-continue-watching-actions"))


class Geometry(unittest.TestCase):
    def reference(self,phase):
        name,digest=gate.PINS[phase]
        result,actual=gate.read_png(ROOT/name)
        self.assertEqual(digest,actual)
        return result

    def test_pinned_structural_anchors_and_strict_per_edge(self):
        for phase in gate.PINS:
            reference=self.reference(phase)
            result=gate.analyze(reference,reference,phase)
            self.assertFalse(result["violations"])
            self.assertEqual(result["scoped_rgb_fraction"],0)
        self.assertEqual(gate.edge_check([0,2,3,7],[2,4,5,9]),[2,2,2,2])

    def test_missing_grip_and_moved_progress_fail(self):
        original=self.reference("sheet")
        candidate=original.copy()
        candidate.paste((26,26,26),(484,137,541,150))
        broken=gate.analyze(original,candidate,"sheet")
        self.assertIn("grip: missing or unreadable native anchor",broken["violations"])
        self.assertIsNone(broken["native"]["grip"])
        original=self.reference("zoom")
        moved=original.copy()
        fill=moved.crop((442,234,478,237))
        moved.paste((60,60,60),(442,234,478,237))
        moved.paste(fill,(446,234))
        broken=gate.analyze(original,moved,"zoom")
        self.assertTrue(any(f.startswith("progress-fill: edge delta") for f in broken["violations"]))
        self.assertGreater(max(map(abs,broken["edge_delta_px"]["progress-fill"])),2)

    def test_wrong_viewport_and_onset_fail_without_weakening_pins(self):
        blank=Image.new("RGB",(1024,576))
        self.assertTrue(gate.native_onset(blank)["violations"])
        with tempfile.TemporaryDirectory() as work:
            target=Path(work)/"tiny.png"
            Image.new("RGB",(32,32)).save(target)
            with self.assertRaises(ValueError):
                gate.read_png(target)


if __name__=="__main__":
    unittest.main()
