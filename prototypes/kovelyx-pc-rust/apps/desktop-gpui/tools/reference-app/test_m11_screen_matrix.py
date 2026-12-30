"""Small offline positive and failure tests for the M11 visual gate."""
import importlib.util
import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

from PIL import Image

spec = importlib.util.spec_from_file_location(
    "check_m11", Path(__file__).with_name("check-m11-screen-matrix.py")
)
gate = importlib.util.module_from_spec(spec)
spec.loader.exec_module(gate)


class Metrics(unittest.TestCase):
    def measure(self, name, mutate=lambda _: None, delta_overrides=None):
        expected, view, _, anchors, cap, region = gate.EXTRA[name]
        native = "f" * 64
        playback = name == "settings-playback"
        known = gate.PLAYBACK_INK if playback else {}
        boxes = {}
        for label, coords in anchors.items():
            shifts = (delta_overrides or {}).get(label, known.get(label, ([0]*4, ""))[0])
            boxes[label] = {
                "reference_box": list(coords),
                "native_box": [a+b for a,b in zip(coords,shifts)],
                "native_minus_reference_px": list(shifts),
            }
        record = {"viewport": list(view), "reference_sha256": expected,
                  "native_sha256": native, "boxes": boxes, "channel_difference_threshold": 16,
                  "comparison_region": list(region), "scoped_changed_fraction": .02}
        mutate(record)
        return gate.assess(record, anchors, view, region, cap, expected, native, playback=playback)

    def test_strict_search_and_settings_with_declared_ink_gaps(self):
        search = self.measure("search-no-results")
        self.assertFalse(search["failures"])
        self.assertTrue(search["strict_all_anchors_within_2px"])
        playback = self.measure("settings-playback")
        self.assertFalse(playback["failures"])
        self.assertFalse(playback["strict_all_anchors_within_2px"])
        self.assertNotIn("back-arrow", playback["documented_ink_differences_not_parity"])
        for delta in ([0, 0, 6, 0], [-11, 0, -6, -8]):
            regressed = self.measure("settings-playback", delta_overrides={"back-arrow": delta})
            self.assertIn("back-arrow", regressed["failures"][0])
        self.assertFalse(self.measure(
            "settings-playback", delta_overrides={"back-arrow": [0, 0, 2, 0]}
        )["failures"])

    def test_missing_corrupt_or_manipulated_measurements_are_refused(self):
        changes = [
            lambda row: row["boxes"].pop("support-ink"),
            lambda row: row["boxes"]["support-ink"].update(native_box=None),
            lambda row: row["boxes"]["support-ink"].update(native_minus_reference_px=[False,0,0,0]),
            lambda row: row.update(viewport=[1042,576]),
            lambda row: row.update(reference_sha256="0"*64),
            lambda row: row.update(scoped_changed_fraction=float("nan")),
            lambda row: row.update(comparison_region=[90,70,1009,239]),
        ]
        for change in changes:
            with self.subTest(change=change), self.assertRaises(ValueError):
                self.measure("search-no-results", change)

    def test_moved_anchor_and_worsened_existing_signed_difference_fail(self):
        search = self.measure("search-no-results", delta_overrides={"title-ink":[3,0,3,0]})
        self.assertIn("title-ink", search["failures"][0])
        for shift in (-96, 95):
            playback = self.measure("settings-playback", delta_overrides={"audio-subtitle":[0,0,shift,0]})
            self.assertIn("audio-subtitle", playback["failures"][0])
        self.assertFalse(self.measure(
            "settings-playback", delta_overrides={"audio-subtitle":[0,0,-94,0]}
        )["failures"])
        changed = self.measure("settings-playback", lambda r: r.update(scoped_changed_fraction=.05))
        self.assertIn("scoped RGB fraction", changed["failures"][0])


class Sources(unittest.TestCase):
    def test_invalid_missing_linked_archived_and_stale_sources(self):
        with tempfile.TemporaryDirectory() as work:
            root = Path(work)
            missing = root / "missing.png"
            with self.assertRaises(ValueError):
                gate.png_hash(missing, (8,8))
            bad = root / "bad.png"
            bad.write_bytes(b"not an image")
            with self.assertRaises(OSError):
                gate.png_hash(bad, (8,8))
            native = root / "native.png"
            Image.new("RGB", (8,8)).save(native)
            self.assertEqual(len(gate.png_hash(native, (8,8))), 64)
            with self.assertRaises(ValueError):
                gate.png_hash(native, (7,8))
            link = root / "link.png"
            link.symlink_to(native)
            with self.assertRaises(ValueError):
                gate.png_hash(link, (8,8))
            with self.assertRaises(ValueError):
                gate.png_hash(native, (8,8), native.stat().st_mtime_ns + 1)
            hard = root / "hardlink.png"
            os.link(native, hard)
            with self.assertRaises(ValueError):
                gate.png_hash(hard, (8,8))
            with self.assertRaises(ValueError):
                gate.validate_run(root)
            for name in ("config","cache"):
                (root / name).mkdir()
            (root / "clip.mp4").write_bytes(b"test run anchor")
            self.assertEqual(gate.validate_run(root)[0], root.resolve())
            with patch.object(gate, "DOCS", root.parent), self.assertRaises(ValueError):
                gate.validate_run(root)

    def test_pinned_release_image_cannot_substitute_for_native_pair(self):
        # Source measurements are mocked only at the hash boundary; input pair
        # validation must reject exact shipping release bytes in a native slot.
        name = "search-no-results"
        sha = gate.EXTRA[name][0]
        with tempfile.TemporaryDirectory() as work, patch.object(
            gate, "validate_run", return_value=(Path(work),0)
        ), patch.object(
            gate, "png_hash", side_effect=lambda path, *_: sha if "search-no-results" in path.name else "0"*64
        ):
            report = gate.measure(Path(work))
        self.assertIn("substituted", report[name]["failures"][0])


if __name__ == "__main__":
    unittest.main()
