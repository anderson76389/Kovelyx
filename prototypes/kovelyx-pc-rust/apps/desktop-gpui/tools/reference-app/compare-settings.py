#!/usr/bin/env python3
"""Measure four aligned Settings Look layout anchors; not a whole-screen parity gate."""
import argparse
import hashlib
import json
from pathlib import Path
import sys
from PIL import Image, ImageChops

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from visual_pair import ink_bounds, max_channel
from compare import grayscale_ink


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("reference", type=Path)
    parser.add_argument("gpui", type=Path)
    args = parser.parse_args()
    with Image.open(args.reference) as a, Image.open(args.gpui) as b:
        reference, native = a.convert("RGB"), b.convert("RGB")
    if reference.size != native.size or reference.size != (1100, 860):
        raise ValueError(f"expected matching raw 1100×860 captures, got {reference.size} and {native.size}")
    masks = {
        "category-pane": ([60, 20, 300, 70], 26),
        "search-field": ([360, 144, 722, 86], 34),
        "appearance-and-layout-group": ([360, 225, 722, 172], 26),
    }
    regions = {}
    for key, (region, color) in masks.items():
        anchor = {"id": key, "region": region, "target_rgb": [color] * 3, "color_tolerance": 0}
        regions[key] = (ink_bounds(reference, anchor), ink_bounds(native, anchor))
    regions["look-heading"] = (
        grayscale_ink(reference, (368, 101, 186, 45), 232),
        grayscale_ink(native, (368, 101, 186, 45), 232),
    )
    measurements = {}
    for key, (a, b) in regions.items():
        delta = [y - x for x, y in zip(a, b)] if a and b else None
        measurements[key] = {"reference_box": a, "gpui_box": b, "gpui_minus_reference_px": delta}
    errors = max_channel(ImageChops.difference(reference, native))
    report = {
        "fixture": "Settings root Look, 1100×860 at 1×; differing session state and copy",
        "anchors": measurements, "channel_difference_threshold": 16,
        "informational_raw_changed_fraction": sum(errors.histogram()[17:]) / (1100 * 860),
        "reference_sha256": hashlib.sha256(args.reference.read_bytes()).hexdigest(),
        "gpui_sha256": hashlib.sha256(args.gpui.read_bytes()).hexdigest(),
    }
    print(json.dumps(report, indent=2))
    return 0 if all(v["gpui_minus_reference_px"] is not None and
                    max(map(abs, v["gpui_minus_reference_px"])) <= 2 for v in measurements.values()) else 1


if __name__ == "__main__":
    raise SystemExit(main())
