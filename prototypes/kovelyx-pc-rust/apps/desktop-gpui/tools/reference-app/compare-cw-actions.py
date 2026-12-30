#!/usr/bin/env python3
"""Measure same-phase, raw original and GPUI 1024×576 Continue Watching actions."""
import argparse
import hashlib
import json
from pathlib import Path
from PIL import Image, ImageChops, ImageDraw

BLUE = (82, 151, 196)
LABELS = ("details", "manual", "restart", "watched", "remove")
SHEET = {
    "handle": ((486, 133, 538, 154), (58, 64, 64)),
    "poster": ((210, 156, 292, 262), BLUE),
    "title": ((288, 180, 490, 212), "white"),
    "subtitle": ((289, 212, 490, 234), "muted"),
    "header-divider": ((217, 265, 807, 273), (29, 31, 31)),
}
ZOOM = {
    "poster": ((405, 0, 620, 265), BLUE),
    "title": ((440, 265, 585, 294), "white"),
    "subtitle": ((436, 295, 588, 318), "muted"),
}
for label, y in zip(LABELS, (298, 354, 410, 466, 522)):
    SHEET[f"{label}-icon-tile"] = ((214, y - 22, 258, y + 22), (59, 59, 59))
    SHEET[f"{label}-icon"] = ((218, y - 18, 254, y + 18), "white")
    SHEET[f"{label}-label"] = ((262, y - 21, 475, y + 21), "white")
for label, y in zip(LABELS, (353, 406, 459, 512, 565)):
    ink = "danger" if label == "remove" else "white"
    ZOOM[f"{label}-label"] = ((384, y - 18, 583, min(576, y + 18)), ink)
    ZOOM[f"{label}-icon"] = ((606, y - 18, 645, min(576, y + 18)), ink)
    if label != "remove":
        ZOOM[f"{label}-lower-divider"] = ((450, y + 23, 600, y + 31), (42, 42, 42))


def bounds(im, roi, target):
    crop = im.crop(roi)
    data = iter(crop.tobytes())
    test = {
        "white": lambda c: min(c) >= 205,
        "muted": lambda c: min(c) >= 120 and max(c) <= 195,
        "danger": lambda c: c[0] >= 100 and c[0] > max(c[1], c[2]) + 35,
    }.get(target, lambda c: c == target)
    mask = Image.new("L", crop.size)
    mask.putdata([255 if test(c) else 0 for c in zip(data, data, data)])
    box = mask.getbbox()
    return None if box is None else [v + roi[i % 2] for i, v in enumerate(box)]


def panel(im, phase, surface):
    # The connected exact fill containing the body seed excludes underlying shelf pixels.
    roi = (190, 110, 834, 576) if phase == "sheet" else (330, 290, 694, 576)
    seeds = ((512, 545),) if phase == "sheet" else tuple(
        (590, y) for y in (353, 406, 459, 512, 550)
    )
    mask = im.crop(roi)
    hit = (1, 254, 1)
    for x, y in seeds:
        if im.getpixel((x, y)) == surface:
            ImageDraw.floodfill(mask, (x - roi[0], y - roi[1]), hit)
    box = bounds(mask, (0, 0, mask.width, mask.height), hit)
    return [v + roi[i % 2] for i, v in enumerate(box)] if box else None



def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("phase", choices=("sheet", "zoom"))
    parser.add_argument("reference", type=Path)
    parser.add_argument("native", type=Path, nargs="?")
    parser.add_argument("--native-surface", default="1a1a1a", help="native panel RGB hex (no #)")
    args = parser.parse_args()
    im = [(a, Image.open(a).convert("RGB")) for a in (args.reference, args.native) if a]
    assert all(x.size == (1024, 576) for _, x in im)
    phase_anchors = SHEET if args.phase == "sheet" else ZOOM
    surfaces = [(26, 26, 26), tuple(bytes.fromhex(args.native_surface))]
    assert len(surfaces[1]) == 3
    measured = [{**{n: bounds(i, roi, t) for n, (roi, t) in phase_anchors.items()},
                 "panel-fill": panel(i, args.phase, surface)}
                for (_, i), surface in zip(im, surfaces)]
    out = {"phase": args.phase, "viewport": [1024, 576], "reference_boxes": measured[0],
           "reference_sha256": hashlib.sha256(args.reference.read_bytes()).hexdigest()}
    if args.native:
        a, b = measured
        out.update(native_boxes=b, native_sha256=hashlib.sha256(args.native.read_bytes()).hexdigest(),
                   native_minus_reference_px={n: [j - i for i, j in zip(a[n], b[n])]
                                              if a[n] and b[n] else None for n in a})
        roi = (202, 131, 822, 566) if args.phase == "sheet" else (372, 327, 652, 576)
        r, g, blue = ImageChops.difference(im[0][1].crop(roi), im[1][1].crop(roi)).split()
        hist = ImageChops.lighter(ImageChops.lighter(r, g), blue).histogram()
        out.update(comparison_region=roi, channel_difference_threshold=16,
                   scoped_changed_fraction=sum(hist[17:])/sum(hist))
    print(json.dumps(out, indent=2))


if __name__ == "__main__":
    main()
