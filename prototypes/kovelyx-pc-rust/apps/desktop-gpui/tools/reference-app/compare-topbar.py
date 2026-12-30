#!/usr/bin/env python3
"""Compare reviewable raw releases/native frames; only score the top chrome ROI."""
import argparse
import hashlib
import json
from pathlib import Path
from PIL import Image, ImageChops

# Crop regions define the individual named controls and do not move either image.
GEOMETRY = {
    "topbar-adaptive": ((1024, 576), {
        "selected-fill": ((411, 10, 468, 59), 25),
        "home-icon": ((424, 20, 455, 47), 205),
        "search-icon": ((473, 20, 502, 47), 90),
        "library-icon": ((521, 20, 550, 47), 90),
        "profile-icon": ((568, 20, 600, 47), 205),
    }),
    "topbar-expanded": ((720, 576), {
        "selected-fill": ((246, 10, 364, 58), 25),
        "home-icon-and-label": ((148, 18, 245, 50), 90),
        "search-icon-and-label": ((258, 18, 350, 50), 200),
        "library-icon-and-label": ((369, 18, 467, 50), 90),
        "settings-avatar-and-label": ((475, 18, 573, 50), 90),
    }),
    "topbar-adaptive-hover": ((1024, 576), {
        "frosted-track": ((274, 6, 750, 62), 15),
        "home-icon-and-label": ((300, 20, 390, 48), 200),
        "search-icon-and-label": ((410, 20, 506, 48), 90),
        "library-icon-and-label": ((525, 20, 618, 48), 90),
        "settings-avatar-and-label": ((627, 20, 730, 48), 90),
    }),
}


def bounds(image, crop, threshold):
    y = image.crop(crop).convert("L")
    box = y.point(lambda level: 255 if level > threshold else 0).getbbox()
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
    for key, (crop, threshold) in geometry.items():
        aa, bb = [bounds(image, crop, threshold) for image in (a, b)]
        boxes[key] = {"reference_box": aa, "native_box": bb,
                      "native_minus_reference_px": [y - x for x, y in zip(aa, bb)] if aa and bb else None}
    crop = (0, 7, size[0], 62)
    red, green, blue = ImageChops.difference(a.crop(crop), b.crop(crop)).split()
    hist = ImageChops.lighter(red, ImageChops.lighter(green, blue)).histogram()
    budget_ok = all(row["native_minus_reference_px"] is not None
                    and max(map(abs, row["native_minus_reference_px"])) <= 2 for row in boxes.values())
    print(json.dumps({
        "viewport": size, "top_chrome_comparison_region": crop, "boxes": boxes,
        "max_declared_edge_difference_px": 2, "geometry_within_budget": budget_ok,
        "channel_difference_threshold": 16, "top_chrome_changed_fraction": sum(hist[17:])/(size[0]*55),
        "release_sha256": hashlib.sha256(args.release.read_bytes()).hexdigest(),
        "native_sha256": hashlib.sha256(args.native.read_bytes()).hexdigest(),
    }, indent=2))
    return 0 if budget_ok else 1


if __name__ == "__main__":
    raise SystemExit(main())
