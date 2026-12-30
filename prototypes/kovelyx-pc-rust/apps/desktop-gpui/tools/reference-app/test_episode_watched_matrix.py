"""Numerical reference checker regressions without altering original capture files."""
import importlib.util
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest

from PIL import Image

TOOL=Path(__file__).with_name("check-episode-watched.py")
spec=importlib.util.spec_from_file_location("episode_sheet",TOOL)
gate=importlib.util.module_from_spec(spec)
spec.loader.exec_module(gate)
ROOT=Path(os.environ.get("EPISODE_WATCHED_RELEASE",Path(__file__).resolve().parents[4]/"docs/gpui/native-episode-watched-reference/release"))


class EpisodeWatchedChecks(unittest.TestCase):
    def load(self,state):
        image,digest=gate.png(ROOT/f"episode-watched-{state}.png")
        self.assertEqual(digest,gate.PINS[state])
        return image

    def test_all_pinned_original_states_have_expected_row_counts_and_anchors(self):
        for state in gate.STATE:
            with self.subTest(state=state):
                proof=self.load(state)
                result=gate.compare(proof,proof,state)
                self.assertEqual(len(result["reference_tile_runs"]),len(gate.STATE[state][2]))
                self.assertFalse(result["failures"])
                self.assertEqual(result["rgb_changed_fraction"],0)
        # Compare operates on decoded pixels; CLI separately refuses reuse of a reference file.

    def test_missing_grip_and_moved_label_are_rejected(self):
        image=self.load("default")
        defect=image.copy()
        defect.paste(gate.FILL,(550,720,600,733))
        result=gate.compare(image,defect,"default")
        self.assertIsNone(result["native_boxes"]["grip"])
        self.assertIn("grip: missing or unreadable native anchor",result["failures"])
        moved=image.copy()
        label=moved.crop((328,878,567,903))
        moved.paste(gate.FILL,(328,878,570,903))
        moved.paste(label,(332,878))
        result=gate.compare(image,moved,"default")
        self.assertEqual(result["native_minus_release_edges_px"]["action-2-label"],[4,0,4,0])
        self.assertTrue(any(f.startswith("action-2-label: ") for f in result["failures"]))

    def test_wrong_action_count_wrong_viewport_and_release_substitute_fail(self):
        image=self.load("season-two")
        defect=image.copy()
        defect.paste(gate.FILL,(278,927,319,966))
        result=gate.compare(image,defect,"season-two")
        self.assertIn("action row count: expected 2, found 1",result["failures"])
        with tempfile.TemporaryDirectory() as work:
            folder=Path(work)
            spoof=folder/"native-episode-watched-default.png"
            shutil.copyfile(ROOT/"episode-watched-default.png",spoof)
            response=subprocess.run([sys.executable,str(TOOL),str(ROOT),str(spoof),"--state","default"],
                    capture_output=True,text=True,timeout=10)
            self.assertNotEqual(response.returncode,0)
            self.assertIn("substituted or repeated screenshot",response.stderr)
            Image.new("RGB",(1150,995)).save(spoof)
            with self.assertRaises(ValueError):
                gate.png(spoof)


if __name__=="__main__":
    unittest.main()
