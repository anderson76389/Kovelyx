"""Small regressions for aliases and target-specific dependency declarations."""
import runpy
import unittest
from pathlib import Path

CHECK = runpy.run_path(str(Path(__file__).with_name("check-architecture.py")))

class Boundaries(unittest.TestCase):
    def test_gpui_aliases_across_tables(self):
        manifest = {"target": {"cfg(windows)": {"build-dependencies": {"winui": {"workspace": True}}}},
                    "dev-dependencies": {"harness": {"package": "gpui_platform", "version": "0.3"}},
                    "dependencies": {"gpui": "0.3", "safe": "1"}}
        names = list(CHECK["dependency_names"](manifest, {"winui": {"package": "gpui-window"}}))
        self.assertEqual(sorted(n for n in names if CHECK["gpui"](n)), ["gpui", "gpui-window", "gpui_platform"])
        self.assertFalse(CHECK["gpui"]("my-gpui-format"))

    def test_framework_and_webview_wrappers(self):
        for name in ("tauri", "tauri-runtime-wry", "wry", "webkit2gtk-sys", "webview2_com", "webview2-com-sys",
                     "objc2-web-kit", "javascriptcore-rs-sys"):
            self.assertTrue(CHECK["webview"](name), name)
        for name in ("windows", "objc2", "web-sys", "my-tauri-format"):
            self.assertFalse(CHECK["webview"](name), name)

if __name__ == "__main__":
    unittest.main()
