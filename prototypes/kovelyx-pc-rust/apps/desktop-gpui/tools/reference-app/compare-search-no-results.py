#!/usr/bin/env python3
"""Pair the raw 1024x576 Search/no-matches state without claiming other empty states."""
import argparse
import hashlib
import json
from pathlib import Path
from PIL import Image, ImageChops

MEASURE = {
    "query-field-fill": ((80, 62, 1012, 133), lambda c: c == (34, 34, 34)),
    "query-ink": ((94, 78, 180, 114), lambda c: min(c) >= 205),
    "clear-glyph": ((968, 79, 999, 112), lambda c: min(c) >= 120 and max(c) <= 210),
    "no-results-card-fill": ((88, 146, 1010, 241), lambda c: c == (26, 26, 26)),
    "title-ink": ((98, 162, 315, 198), lambda c: min(c) >= 205),
    "support-ink": ((98, 196, 690, 223), lambda c: min(c) >= 112 and max(c) < 205),
}


def bounds(im, roi, test):
    crop = im.crop(roi)
    data = iter(crop.tobytes())
    mask = Image.new("L", crop.size)
    mask.putdata([255 if test(c) else 0 for c in zip(data, data, data)])
    box = mask.getbbox()
    return [v + roi[i % 2] for i, v in enumerate(box)] if box else None


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("release", type=Path)
    parser.add_argument("native", type=Path, nargs="?")
    args = parser.parse_args()
    paths = [p for p in (args.release, args.native) if p]
    images = [Image.open(p).convert("RGB") for p in paths]
    assert all(im.size == (1024, 576) for im in images)
    report = {"scene": "Search: nothing, ready, public catalog no matches", "viewport": [1024, 576],
              "reference_sha256": hashlib.sha256(args.release.read_bytes()).hexdigest()}
    slots = {}
    for key, (roi, pred) in MEASURE.items():
        first = bounds(images[0], roi, pred)
        item = slots[key] = {"reference_box": first}
        if args.native:
            second = bounds(images[1], roi, pred)
            item.update(native_box=second, native_minus_reference_px=[j-i for i,j in zip(first,second)]
                                                       if first and second else None)
    if args.native:
        region = (80, 66, 1009, 239)
        a, b = [im.crop(region) for im in images]
        r, g, blue = ImageChops.difference(a, b).split()
        hist = ImageChops.lighter(ImageChops.lighter(r,g), blue).histogram()
        report.update(native_sha256=hashlib.sha256(args.native.read_bytes()).hexdigest(),
                      comparison_region=region, channel_difference_threshold=16,
                      scoped_changed_fraction=sum(hist[17:])/sum(hist),
                      measured_bounds_within_2px=all(
                          row["native_minus_reference_px"] is not None
                          and max(map(abs,row["native_minus_reference_px"])) <= 2
                          for row in slots.values()))
    report.update(boxes=slots)
    print(json.dumps(report,indent=2))


if __name__ == "__main__":
    main()
