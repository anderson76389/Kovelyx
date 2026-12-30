import unittest

from PIL import Image, ImageDraw
from visual_pair import measure_pair


class VisualPairTests(unittest.TestCase):
    def setUp(self):
        self.ref = Image.new("RGB", (22, 18))
        ImageDraw.Draw(self.ref).rectangle((5, 6, 12, 11), fill="white")
        self.manifest = {"screen": "fixture", "state": "paused", "viewport_px": [22, 18],
                         "max_edge_error_px": 2, "pixel_threshold": 10,
                         "anchors": [{"id": "button", "region": [1, 2, 20, 15],
                                      "target_rgb": [255, 255, 255], "color_tolerance": 16}]}

    def test_exact_and_extent_changes(self):
        exact, _ = measure_pair(self.ref, self.ref, self.manifest)
        self.assertTrue(exact["declared_checks_passed"])
        self.assertEqual(exact["changed_pixels"], 0)
        self.assertEqual(exact["anchors"]["button"]["reference_box"], [5, 6, 13, 12])
        native = Image.new("RGB", self.ref.size)
        ImageDraw.Draw(native).rectangle((7, 7, 16, 12), fill="white")
        report, _ = measure_pair(self.ref, native, self.manifest)
        a = report["anchors"]["button"]
        self.assertEqual(a["edge_delta"], [2, 1, 4, 1])
        self.assertEqual(a["size_delta"], [2, 0])
        self.assertEqual(a["center_delta"], [3, 1])
        self.assertFalse(report["declared_checks_passed"])

    def test_color_errors_do_not_disappear_behind_matching_geometry(self):
        darker = self.ref.point(lambda v: max(v - 12, 0))
        report, _ = measure_pair(self.ref, darker, {**self.manifest, "max_changed_fraction": 0.01})
        self.assertTrue(report["geometry_within_budget"])
        self.assertEqual(report["changed_pixels"], 48)
        self.assertFalse(report["declared_checks_passed"])

    def test_absence_dimension_and_bad_region(self):
        report, _ = measure_pair(self.ref, Image.new("RGB", self.ref.size), self.manifest)
        self.assertIsNone(report["anchors"]["button"]["gpui_box"])
        self.assertFalse(report["declared_checks_passed"])
        with self.assertRaises(ValueError):
            measure_pair(self.ref, self.ref.resize((11, 9)), self.manifest)
        self.manifest["anchors"][0]["region"] = [20, 10, 4, 4]
        with self.assertRaises(ValueError):
            measure_pair(self.ref, self.ref, self.manifest)

    def test_track_exclusion_rejects_a_missing_thumb(self):
        self.manifest["anchors"][0]["exclude_y"] = [6, 11]
        result, _ = measure_pair(self.ref, self.ref, self.manifest)
        self.assertFalse(result["declared_checks_passed"])


if __name__ == "__main__":
    unittest.main()
