#!/usr/bin/env python3
"""Compare typed public Search results without scoring session-only shell decorations."""
import argparse
import hashlib
import json
from pathlib import Path
from PIL import Image, ImageChops

ANCHORS = {
    "query-field": ((79, 62, 1012, 132), (34, 34, 34)),
    "owl-query-ink": ((94, 78, 146, 114), "bright"),
    "clear-glyph-ink": ((968, 79, 999, 112), "muted"),
    "shelf-heading": ((84, 150, 305, 184), "bright"),
    "poster-fill": ((83, 183, 287, 459), (82, 151, 196)),
    "poster-label": ((85, 455, 271, 483), "bright"),
}


def bounds(im, roi, target):
    crop = im.crop(roi)
    pixels = iter(crop.tobytes())
    mask = Image.new("L", crop.size)
    matches = {
        "bright": lambda c: min(c) >= 205,
        "muted": lambda c: 120 <= min(c) and max(c) <= 210,
    }
    test = matches.get(target, lambda c: c == target)
    mask.putdata([255 if test(c) else 0 for c in zip(pixels, pixels, pixels)])
    box = mask.getbbox()
    return None if box is None else [number + roi[i % 2] for i, number in enumerate(box)]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("release", type=Path)
    parser.add_argument("native", type=Path)
    args = parser.parse_args()
    a, b = [Image.open(path).convert("RGB") for path in (args.release, args.native)]
    assert a.size == b.size == (1024, 576)
    anchors = {}
    for key, (roi, target) in ANCHORS.items():
        first, second = bounds(a, roi, target), bounds(b, roi, target)
        anchors[key] = {"reference_box": first, "native_box": second,
                        "native_minus_reference_px": [y - x for x, y in zip(first, second)]
                        if first and second else None}
    crop = (80, 65, 1010, 483)
    r, g, blue = ImageChops.difference(a.crop(crop), b.crop(crop)).split()
    hist = ImageChops.lighter(ImageChops.lighter(r, g), blue).histogram()
    print(json.dumps({
        "viewport": a.size, "comparison_region": crop, "boxes": anchors,
        "channel_difference_threshold": 16,
        "scoped_changed_fraction": sum(hist[17:])/sum(hist),
        "release_sha256": hashlib.sha256(args.release.read_bytes()).hexdigest(),
        "native_sha256": hashlib.sha256(args.native.read_bytes()).hexdigest(),
    }, indent=2))


if __name__ == "__main__":
    main()
