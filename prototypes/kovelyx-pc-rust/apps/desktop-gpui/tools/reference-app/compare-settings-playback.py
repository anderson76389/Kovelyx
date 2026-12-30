#!/usr/bin/env python3
"""Measure equivalent original and GPUI Settings Playback views at 1100x860, 1x."""
import argparse
import hashlib
import json
from pathlib import Path
from PIL import Image, ImageChops

ROWS = ("player", "stream-selection", "up-next", "skip-segments",
        "player-interface", "audio", "subtitles", "video", "p2p")
ANCHORS = {
    "active-media-pill": ((75, 306, 340, 376), (42, 42, 42)),
    "active-media-backplate": ((94, 321, 131, 360), (72, 72, 72)),
    "media-caption": ((136, 327, 228, 358), "bright"),
    "back-arrow": ((388, 112, 421, 148), "bright"),
    "playback-header": ((426, 110, 620, 153), "bright"),
    "playback-rows-surface": ((384, 160, 1064, 817), (26, 26, 26)),
}
for i, row in enumerate(ROWS):
    y = 179 + i * 72
    ANCHORS[row + "-title"] = ((404, y, 742, y + 23), "bright")
    ANCHORS[row + "-subtitle"] = ((404, y + 24, 856, y + 50), "muted")


def bounds(im, roi, target):
    crop = im.crop(roi)
    data = iter(crop.tobytes())
    pred = {
        "bright": lambda c: min(c) >= 205,
        "muted": lambda c: min(c) >= 112 and max(c) < 205,
    }.get(target, lambda c: c == target)
    mask = Image.new("L", crop.size)
    mask.putdata([255 if pred(c) else 0 for c in zip(data, data, data)])
    box = mask.getbbox()
    return [v + roi[i % 2] for i, v in enumerate(box)] if box else None


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("release", type=Path)
    parser.add_argument("native", type=Path, nargs="?")
    args = parser.parse_args()
    paths = [p for p in (args.release, args.native) if p]
    images = [Image.open(p).convert("RGB") for p in paths]
    assert all(im.size == (1100, 860) for im in images)
    report = {"scene": "Settings Playback root, Media category, nine release rows",
              "viewport": [1100, 860], "reference_sha256": hashlib.sha256(args.release.read_bytes()).hexdigest()}
    slots = {}
    for key, (roi, pred) in ANCHORS.items():
        first = bounds(images[0], roi, pred)
        item = slots[key] = {"roi": roi, "reference_box": first}
        if args.native:
            second = bounds(images[1], roi, pred)
            item.update(native_box=second, native_minus_reference_px=[j-i for i,j in zip(first,second)]
                                                       if first and second else None)
    if args.native:
        region = (68, 105, 1065, 815)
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
