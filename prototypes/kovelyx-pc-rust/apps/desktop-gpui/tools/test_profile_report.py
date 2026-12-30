"""Pure aggregation tests, never run the native app or invent benchmark artifacts."""
import importlib.util
from pathlib import Path
import unittest
spec=importlib.util.spec_from_file_location("report", Path(__file__).parent / "report-app-profile.py")
report=importlib.util.module_from_spec(spec)
spec.loader.exec_module(report)

class Report(unittest.TestCase):
    def test_missing_data_is_not_zero(self):
        self.assertEqual(report.summarize([None,None])["n"],0)
        self.assertIsNone(report.summarize([None])["median"])
    def test_numeric_distribution_and_invalid_samples(self):
        self.assertEqual(report.summarize([6,3,None,9])["median"],6)
        self.assertEqual(report.summarize([6,3,None,9])["p95_nearest_rank"],9)
        for invalid in [True,-1,float("NaN"),"4"]:
            with self.assertRaises(ValueError):
                report.summarize([invalid])
    def test_reject_incomplete_native_run(self):
        with self.assertRaises(ValueError):
            report.validate({"schema":2,"case":"seeded","os":"linux","closed_window":False}, "seeded")
        fixture = {"schema":2,"case":"seeded","os":"linux","closed_window":True, "first_artwork_draw_ms":2,
                   "starting_state":{"back_depth":0},"cycles":[{"iteration":1,"state":{"back_depth":1}}]}
        fixture.update(dict(zip(report.STARTUP,range(1,7))))
        with self.assertRaisesRegex(ValueError,"back stack"):
            report.validate(fixture,"seeded")
if __name__=="__main__":
    unittest.main()
