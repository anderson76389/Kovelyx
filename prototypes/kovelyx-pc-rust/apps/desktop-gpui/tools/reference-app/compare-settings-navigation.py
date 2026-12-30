#!/usr/bin/env python3
"""Measure Settings navigation anchors from raw, equivalent release and GPUI windows."""
import argparse
import hashlib
import json
from pathlib import Path
from PIL import Image, ImageChops

# Half-open ROIs avoid including adjacent rows/controls with the same fill.
WIDE = {
    "sidebar-divider": ((70, 165, 347, 188), (73, 69, 79)),
    "watch-active-indicator": ((75, 306, 340, 376), (42, 42, 42)),
    "watch-icon-backplate": ((94, 321, 131, 360), (72, 72, 72)),
    "watch-header-ink": ((385, 106, 550, 147), "ink"),
    "watch-rows-surface": ((380, 232, 1067, 393), (26, 26, 26)),
}
NARROW = {
    "settings-header-ink": ((80, 14, 270, 67), "ink"),
    "search-field-fill": ((79, 65, 1012, 137), (34, 34, 34)),
}


def box(image, roi, target):
    crop = image.crop(roi)
    data = iter(crop.tobytes())
    mask = Image.new("L", crop.size)
    mask.putdata([
        255 if (min(pixel) >= 205 if target == "ink" else pixel == target) else 0
        for pixel in zip(data, data, data)
    ])
    bounds = mask.getbbox()
    return None if bounds is None else [v + roi[i % 2] for i, v in enumerate(bounds)]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("state", choices=("wide-watch", "narrow-root"))
    parser.add_argument("release", type=Path)
    parser.add_argument("native", type=Path)
    args = parser.parse_args()
    a, b = [Image.open(path).convert("RGB") for path in (args.release, args.native)]
    wide = args.state == "wide-watch"
    assert a.size == b.size == ((1100, 860) if wide else (1024, 576))
    anchors = WIDE if wide else NARROW
    region = (68, 105, 1067, 434) if wide else (80, 12, 1007, 138)
    boxes = {}
    for key, (roi, target) in anchors.items():
        first, second = box(a, roi, target), box(b, roi, target)
        boxes[key] = {"reference_box": first, "native_box": second,
                      "native_minus_reference_px": [y - x for x, y in zip(first, second)]
                      if first and second else None}
    channels = ImageChops.difference(a.crop(region), b.crop(region)).split()
    hist = ImageChops.lighter(ImageChops.lighter(*channels[:2]), channels[2]).histogram()
    print(json.dumps({
        "state": args.state, "viewport": a.size, "comparison_region": region,
        "boxes": boxes, "channel_difference_threshold": 16,
        "scoped_changed_fraction": sum(hist[17:]) / sum(hist),
        "release_sha256": hashlib.sha256(args.release.read_bytes()).hexdigest(),
        "native_sha256": hashlib.sha256(args.native.read_bytes()).hexdigest(),
    }, indent=2))


if __name__ == "__main__":
    main()
