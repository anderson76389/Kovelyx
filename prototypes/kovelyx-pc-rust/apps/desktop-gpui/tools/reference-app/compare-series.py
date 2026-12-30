#!/usr/bin/env python3
"""Compare the released Series component to its in-app native route."""
import argparse
import hashlib
import json
from pathlib import Path
from PIL import Image, ImageChops

GEOMETRY = {
    "series-season-one": ((1024, 576), {
        "section-title-ink": ((22, 68, 159, 102), "light"),
        "selected-season-fill": ((23, 106, 148, 162), "depart"),
        "first-thumbnail-top-and-sides": ((24, 164, 373, 244), "blue"),
        "second-thumbnail-top-and-sides": ((376, 164, 727, 244), "blue"),
        "first-episode-title-ink": ((34, 296, 187, 325), "light"),
        "first-episode-overview-ink": ((37, 327, 260, 345), "body"),
        "first-episode-date-ink": ((275, 348, 357, 369), "date"),
        "visible-progress-fill": ((33, 368, 128, 383), "light"),
        "horizontal-scroll-thumb": ((23, 389, 720, 404), "depart"),
    }),
    "series-season-two": ((720, 576), {
        "section-title-ink": ((11, 68, 141, 98), "light"),
        "selected-season-fill": ((123, 102, 239, 154), "depart"),
        "first-thumbnail-top-and-sides": ((11, 158, 317, 233), "blue"),
        "second-thumbnail-top-and-sides": ((318, 158, 625, 233), "blue"),
        "first-episode-title-ink": ((22, 267, 171, 295), "light"),
        "first-episode-overview-ink": ((24, 296, 227, 319), "body"),
        "first-episode-date-ink": ((220, 318, 304, 339), "date"),
        "unavailable-badge-fill": ((501, 169, 614, 202), "rust"),
        "horizontal-scroll-thumb": ((12, 351, 556, 368), "depart"),
    }),
}


def can_count(pixel, mode):
    r, g, b = pixel
    if mode == "light":
        return min(r,g,b) >= 205
    if mode == "depart":
        return max(abs(c - 13) for c in pixel) >= 10
    if mode == "blue":
        return b > 110 and b - r > 40 and g - r > 22
    if mode == "body":
        return min(r,g,b) > 175
    if mode == "date":
        return min(r,g,b) > 155
    if mode == "rust":
        return r > b + 5 and r > g + 3
    raise ValueError(mode)


def bounds(image, crop, mode):
    probe = image.crop(crop)
    mask = Image.new("L", probe.size)
    raw = iter(probe.tobytes())
    mask.putdata([255 if can_count(pixel, mode) else 0 for pixel in zip(raw, raw, raw)])
    box = mask.getbbox()
    return None if box is None else [
        box[0] + crop[0], box[1] + crop[1], box[2] + crop[0], box[3] + crop[1],
    ]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("case", choices=GEOMETRY)
    parser.add_argument("release", type=Path)
    parser.add_argument("native", type=Path)
    args = parser.parse_args()
    size, geometry = GEOMETRY[args.case]
    a, b = [Image.open(path).convert("RGB") for path in (args.release, args.native)]
    assert a.size == b.size == size, (a.size, b.size, size)
    boxes = {}
    for key, (crop, mode) in geometry.items():
        aa, bb = [bounds(image, crop, mode) for image in (a, b)]
        boxes[key] = {"reference_box": aa, "native_box": bb,
                      "native_minus_reference_px": [y - x for x, y in zip(aa, bb)] if aa and bb else None}
    crop = (0, 68, size[0], 404 if size[0] == 1024 else 368)
    red, green, blue = ImageChops.difference(a.crop(crop), b.crop(crop)).split()
    hist = ImageChops.lighter(red, ImageChops.lighter(green, blue)).histogram()
    budget_ok = all(row["native_minus_reference_px"] is not None
                    and max(map(abs, row["native_minus_reference_px"])) <= 2 for row in boxes.values())
    print(json.dumps({
        "viewport": size, "episodes_comparison_region": crop, "boxes": boxes,
        "max_declared_edge_difference_px": 2, "geometry_within_budget": budget_ok,
        "channel_difference_threshold": 16, "episode_region_changed_fraction": sum(hist[17:])/(size[0]*(crop[3]-crop[1])),
        "release_sha256": hashlib.sha256(args.release.read_bytes()).hexdigest(),
        "native_sha256": hashlib.sha256(args.native.read_bytes()).hexdigest(),
    }, indent=2))
    return 0 if budget_ok else 1


if __name__ == "__main__":
    raise SystemExit(main())
