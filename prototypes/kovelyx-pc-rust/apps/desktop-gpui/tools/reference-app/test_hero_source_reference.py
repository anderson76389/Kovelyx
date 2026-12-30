"""Small offline verifier tests; synthetic changes are never reference data."""
import importlib.util
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

TOOL=Path(__file__).with_name("measure-hero-sources.py")
spec=importlib.util.spec_from_file_location("hero_measure",TOOL)
gate=importlib.util.module_from_spec(spec)
spec.loader.exec_module(gate)
ROOT=Path(os.environ.get("HOME_HERO_REFERENCE",Path(__file__).resolve().parents[4]/"docs/gpui/native-hero-source-picker/release"))

class HeroSourceReference(unittest.TestCase):
    def test_pinned_originals_and_readbacks(self):
        for vp in gate.VIEW:
            local=gate.verify_readback(ROOT/f"hero-sources-{vp}-readback.txt")
            self.assertEqual(len(local["items"]),3)
            for phase in gate.PHASES:
                name=f"hero-sources-{vp}-{phase}.png"
                im,sha=gate.load(ROOT/name,vp)
                self.assertEqual(sha,gate.PINS[name])
                if phase!="selected-home":
                    self.assertIsNotNone(gate.surface(im,vp,phase,(26,26,26)))
                    for roi,criterion in gate.areas(vp,phase).values():
                        self.assertIsNotNone(gate.bounds(im,roi,criterion))

    def test_cleared_record_cannot_display_artificial_selected_hero(self):
        with tempfile.TemporaryDirectory() as work:
            modified=Path(work)/"readback.txt"
            original=(ROOT/"hero-sources-wide-readback.txt").read_text()
            modified.write_text(original.replace("cleared selected=[] homeHero=[]","cleared selected=[] homeHero=[invented]"))
            with self.assertRaises(AssertionError):
                gate.verify_readback(modified)

    def test_native_may_not_reuse_pinned_reference(self):
        original=ROOT/"hero-sources-wide-capped.png"
        process=subprocess.run([sys.executable,str(TOOL),str(ROOT),"--viewport","wide","--phase","capped","--native",str(original)],
                capture_output=True,text=True,timeout=10)
        self.assertNotEqual(process.returncode,0)
        self.assertIn("cannot substitute",process.stderr)

class PairedMatrix(unittest.TestCase):
    def test_strict_budget_and_unchanged_frame_rejection(self):
        spec = importlib.util.spec_from_file_location("hero_matrix", Path(__file__).with_name("check-hero-source-matrix.py"))
        matrix = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(matrix)
        expansion = ["summary-count", "summary-names", "summary-chevron", "section-heading", "selector-fill"]
        reports = {}
        for vp in matrix.VIEWPORTS:
            for phase in matrix.PHASES:
                names = expansion.copy()
                if phase != "collapsed":
                    names += [f"row-{i}-{kind}" for i in (1, 2, 3) for kind in ("title", "description", "switch")]
                reports[vp,phase] = {"native_sha256":f"{vp}-{phase}", "native_minus_original_px":{k:[0,0,2,0] for k in names}}
        self.assertTrue(matrix.validate(reports, True)[1])
        reports["wide","collapsed"]["native_minus_original_px"]["section-heading"] = [3,0,0,0]
        record, protected_pass = matrix.validate(reports, False)
        self.assertTrue(protected_pass)
        self.assertEqual((record["passed_anchors"],record["total_anchors"]), (93,94))
        self.assertFalse(matrix.validate(reports, True)[1])
        reports["wide","capped"]["native_minus_original_px"]["row-2-switch"] = None
        self.assertFalse(matrix.validate(reports, False)[1])
        reports["wide","cleared"]["native_sha256"] = "wide-capped"
        with self.assertRaises(ValueError):
            matrix.validate(reports, False)


if __name__=="__main__":
    unittest.main()
