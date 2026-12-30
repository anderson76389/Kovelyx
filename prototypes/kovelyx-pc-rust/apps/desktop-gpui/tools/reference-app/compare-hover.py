"""Measure unchanged 1024x576 Home popup screenshots; never generate edited images."""
import argparse
import json
from pathlib import Path

from PIL import Image


def bounds(image, box, criterion):
    x0, y0, x1, y1 = box
    mask = [(x, y) for y in range(y0, min(y1, image.height))
            for x in range(x0, min(x1, image.width)) if criterion(image.getpixel((x, y)))]
    if not mask:
        return None
    return (min(x for x, _ in mask), min(y for _, y in mask),
            max(x for x, _ in mask), max(y for _, y in mask))


def measure(path):
    with Image.open(path) as source:
        image = source.convert("RGB")
    if image.size != (1024, 576):
        raise SystemExit(f"{path}: expected an unchanged 1024x576 capture")
    popup = bounds(image, (0, 0, 455, 405), lambda p: p == (58, 64, 64))
    if popup is None:
        raise SystemExit(f"{path}: no Nuvio hover popup border")
    x, y, right, bottom = popup
    title = bounds(image, (x + 12, y + 176, x + 224, y + 224), lambda p: min(p) >= 220)
    action_box = (x + 14, bottom - 66, x + 304, bottom - 16)
    action = bounds(image, action_box, lambda p: p == (245, 245, 245))
    action_style = "release-bright"
    if action is None or action[2] - action[0] < 170:
        # Legacy native screenshot had a separate small graphite CTA.
        action_style = "old-graphite"
        action = bounds(image, (x + 14, bottom - 65, x + 132, bottom - 15),
                        lambda p: p == (48, 52, 56))
    metadata = None
    if action_style == "release-bright" and action:
        metadata = bounds(image, (x + 14, y + 245, x + 135, action[1] - 4),
                          lambda p: 155 <= min(p) and max(p) <= 228)
    return {
        "path": str(path),
        "popup": popup,
        "title_ink": title,
        "metadata_ink": metadata,
        "primary_action": action,
        "primary_action_style": action_style,
        "art_samples_rgb": [image.getpixel((x + 220, y + offset))
                            for offset in (36, 100, 180, 230)],
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("reference", type=Path)
    parser.add_argument("native", type=Path)
    args = parser.parse_args()
    reference, native = measure(args.reference), measure(args.native)
    print(json.dumps({"pixel_bounds_inclusive": True, "reference": reference, "native": native}, indent=2))


if __name__ == "__main__":
    main()
