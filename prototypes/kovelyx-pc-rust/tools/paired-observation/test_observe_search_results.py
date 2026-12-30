import copy
import importlib.util
import pathlib
import unittest
spec=importlib.util.spec_from_file_location('observer',pathlib.Path(__file__).with_name('observe-search-results.py'))
o=importlib.util.module_from_spec(spec);spec.loader.exec_module(o)

def numeric():
    # Contract-only dictionaries, not generated or altered screenshots.
    return {"viewport":list(o.VIEW),"comparison_region":list(o.REGION),
            "channel_difference_threshold":16,"release_sha256":o.EXPECTED_RELEASE,
            "native_sha256":"a"*64,"scoped_changed_fraction":.4,
            "boxes":{name:{"reference_box":list(ref),"native_box":list(ref),
                           "native_minus_reference_px":[0,0,0,0]} for name,ref in o.EXPECTED_BOXES.items()}}

class Observation(unittest.TestCase):
    def test_fraction_observed_not_gate(self):
        r=o.assess(numeric(),o.EXPECTED_RELEASE,"a"*64)
        self.assertTrue(r["verified_observation"])
        self.assertTrue(r["all_anchors_within_2px"])
        self.assertEqual(r["scoped_rgb_gt16_fraction"],.4)
        self.assertIsNone(r["scoped_pixel_fraction_cap"])
        self.assertFalse(r["strict_visual_gate"])

    def test_measured_geometry_outside_objective_reported(self):
        m=numeric()
        row=m["boxes"]["poster-label"]
        row["native_box"][2]+=3
        row["native_minus_reference_px"][2]=3
        r=o.assess(m,o.EXPECTED_RELEASE,"a"*64)
        self.assertEqual(r["anchors_within_2px"],5)
        self.assertFalse(r["all_anchors_within_2px"])

    def test_invalid_missing_or_wrong_anchor(self):
        for action in (lambda m:m["boxes"].pop("owl-query-ink"),
                       lambda m:m["boxes"]["poster-fill"].update(native_box=None),
                       lambda m:m["boxes"]["poster-fill"]["native_minus_reference_px"].__setitem__(2,4),
                       lambda m:m["boxes"]["poster-fill"]["reference_box"].__setitem__(0,91),
                       lambda m:m.update(scoped_changed_fraction=float("nan")),
                       lambda m:m.update(channel_difference_threshold=17),
                       lambda m:m.update(native_sha256="b"*64)):
            with self.subTest(action=action),self.assertRaises(ValueError):
                m=numeric(); action(m); o.assess(m,o.EXPECTED_RELEASE,"a"*64)

    def test_real_fresh_reference_labels(self):
        import os
        p=os.environ.get('NUVIO_FRESH_PUBLIC_SEARCH_REFERENCE')
        if p is None: self.skipTest('explicit fresh release frame required')
        self.assertTrue(o.expected_state(pathlib.Path(p)))

if __name__=="__main__":
    unittest.main()
