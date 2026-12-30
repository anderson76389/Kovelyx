"""Check source-derived shell dimensions. This is NOT a paired release-image comparison."""
import argparse
import json
from pathlib import Path
from PIL import Image
from visual_pair import ink_bounds

SOURCE = "https://github.com/NuvioMedia/NuvioDesktop/blob/e0625970a7e5770780c90afb5daf435492607394/composeApp/src/commonMain/kotlin/com/nuvio/app/AppShellComponents.kt"

def measure(directory):
    result = {"source": SOURCE, "state": "1024x576, 1x, selected main tabs", "kind": "source geometry; no reference screenshot", "anchors": {}}
    for i, screen in enumerate(("home", "search", "library", "settings")):
        y = (576 - 4*56)//2 + i*56 + (56-38)//2
        expected = [15, y, 53, y+38]
        with Image.open(directory / f"{screen}.png") as im:
            if im.size != (1024, 576):
                raise ValueError(f"{screen}: expected 1024x576 at 1x")
            box = ink_bounds(im.convert("RGB"), {"id": screen, "region": [8, y-5, 50, 48], "target_rgb": [245]*3, "color_tolerance": 3})
        delta = [b-a for a,b in zip(expected, box)] if box else None
        result["anchors"][screen] = {"expected":expected,"actual":box,"edge_delta":delta, "pass":delta is not None and max(map(abs,delta))<=2}
    return result

if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("directory", type=Path)
    p.add_argument("--out", type=Path)
    args = p.parse_args()
    result = measure(args.directory)
    payload = json.dumps(result, indent=2)+"\n"
    if args.out:
        args.out.write_text(payload)
    print(payload)
    raise SystemExit(0 if all(a["pass"] for a in result["anchors"].values()) else 1)

