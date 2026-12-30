#!/usr/bin/env python3
"""Compare the authentic released Discover genre menu against a real GPUI Search capture."""
import argparse
import hashlib
import json
from pathlib import Path
from PIL import Image, ImageChops

ANCHORS = {
    "genre-chip-fill": ((303, 205, 444, 245), (26, 26, 26)),
    "popover-fill": ((307, 241, 507, 410), (34, 34, 34)),
    "checked-option-ink": ((319, 263, 439, 291), "bright"),
    "checkmark-ink": ((448, 263, 487, 290), "bright"),
    "second-option-ink": ((319, 310, 440, 340), "bright"),
    "third-option-ink": ((319, 358, 440, 388), "bright"),
    "visible-poster-fill": ((80, 276, 308, 413), (82, 151, 196)),
}


def box(image, roi, target):
    data = image.crop(roi)
    raw = iter(data.tobytes())
    pixels = zip(raw, raw, raw)
    mask = Image.new("L", data.size)
    mask.putdata([255 if (min(color) >= 205 if target == "bright" else color == target) else 0
                  for color in pixels])
    bounds = mask.getbbox()
    return None if bounds is None else [number + roi[i % 2] for i, number in enumerate(bounds)]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("release", type=Path)
    parser.add_argument("native", type=Path)
    args = parser.parse_args()
    a, b = [Image.open(path).convert("RGB") for path in (args.release, args.native)]
    assert a.size == b.size == (1024, 576)
    boxes = {}
    for key, (roi, target) in ANCHORS.items():
        first, second = box(a, roi, target), box(b, roi, target)
        boxes[key] = {"reference_box": first, "native_box": second,
                      "native_minus_reference_px": [y - x for x, y in zip(first, second)] if first and second else None}
    crop = (80, 205, 510, 413)
    r, g, blue = ImageChops.difference(a.crop(crop), b.crop(crop)).split()
    hist = ImageChops.lighter(r, ImageChops.lighter(g, blue)).histogram()
    ok = all(row["native_minus_reference_px"] is not None
             and max(map(abs, row["native_minus_reference_px"])) <= 2 for row in boxes.values())
    print(json.dumps({
        "viewport": a.size, "comparison_region": crop, "boxes": boxes,
        "max_declared_edge_difference_px": 2, "geometry_within_budget": ok,
        "channel_difference_threshold": 16,
        "scoped_changed_fraction": sum(hist[17:])/((crop[2]-crop[0])*(crop[3]-crop[1])),
        "release_sha256": hashlib.sha256(args.release.read_bytes()).hexdigest(),
        "native_sha256": hashlib.sha256(args.native.read_bytes()).hexdigest(),
    }, indent=2))
    return 0 if ok else 1


if __name__ == "__main__":
    raise SystemExit(main())
