#!/usr/bin/env python3
"""Measure unchanged 1024×576 packaged Compose/native shelf fixture PNGs."""
import argparse
import hashlib
import json
from pathlib import Path
from PIL import Image, ImageChops

SCOPES = {
    "card": (68, 0, 815, 247),
    "wide": (68, 0, 765, 182),
    "poster": (68, 0, 475, 337),
}
ART_REGIONS = {
    "card": ((84, 40, 448, 120), (449, 40, 808, 120)),
    "wide": ((84, 40, 183, 181), (421, 40, 518, 181)),
    "poster": ((84, 40, 276, 314), (277, 40, 467, 314)),
}


def blue_bounds(image, region):
    """Measure exposed fixture artwork; Card's vertical fade is outside its region."""
    cropped = image.crop(region)
    r, g, b = cropped.split()
    mask = ImageChops.darker(
        b.point(lambda v: 255 if v >= 145 else 0),
        ImageChops.darker(
            ImageChops.subtract(b, r).point(lambda v: 255 if v >= 55 else 0),
            ImageChops.subtract(g, r).point(lambda v: 255 if v >= 42 else 0),
        ),
    )
    bounds = mask.getbbox()
    return [v + region[i % 2] for i, v in enumerate(bounds)] if bounds else None


def measure(ref, native, kind):
    paths = (ref, native)
    images = [Image.open(path).convert("RGB") for path in paths]
    if any(im.size != (1024, 576) for im in images):
        raise SystemExit("Both captures must be unchanged 1024×576 PNGs.")
    difference = ImageChops.difference(*(im.crop(SCOPES[kind]) for im in images))
    delta = [max(pixel) for pixel in difference.getdata()]
    anchors = []
    for i, region in enumerate(ART_REGIONS[kind]):
        expected, actual = [blue_bounds(im, region) for im in images]
        anchors.append({
            "artwork": i + 1,
            "region": region,
            "release_bounds": expected,
            "gpui_bounds": actual,
            "gpui_minus_release": None if not (expected and actual)
            else [second - first for first, second in zip(expected, actual)],
        })
    return {
        "viewport": [1024, 576],
        "scope": SCOPES[kind],
        "raw_sha256": {p.name: hashlib.sha256(p.read_bytes()).hexdigest() for p in paths},
        "anchors": anchors,
        "percent_pixels_exceeding_channel_delta_16": round(100 * sum(v > 16 for v in delta) / len(delta), 3),
    }


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("reference_directory", type=Path)
    parser.add_argument("native_directory", type=Path)
    parser.add_argument("--out", type=Path)
    args = parser.parse_args()
    pairs = {}
    for kind in SCOPES:
        name = f"cw-{kind}.png"
        release = args.reference_directory / f"release-{name}"
        if not release.exists():
            release = args.reference_directory / name
        pairs[kind] = measure(release, args.native_directory / name, kind)
    report = json.dumps(pairs, indent=2) + "\n"
    if args.out:
        args.out.write_text(report)
    else:
        print(report, end="")
