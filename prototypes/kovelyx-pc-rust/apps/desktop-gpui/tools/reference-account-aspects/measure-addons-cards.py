#!/usr/bin/env python3
"""Compare the three empty Addons surfaces from same-size dark 1x release/native frames."""
import argparse
import json
from pathlib import Path
from PIL import Image, ImageChops, ImageDraw

VIEWPORTS = {(1280,720), (1280,800), (1024,768), (1680,720), (2560,720), (700,576), (1024,576)}
FILL = (26, 26, 26)


def array_boxes(frame):
    # The input button/field/text may divide interior pixels. Sample the connected
    # surface near the measured left edge, not labels, controls or raw image area.
    width, height = frame.size
    if (width, height) not in VIEWPORTS:
        raise ValueError(f"unmeasured viewport {width}x{height}")
    split = width - 68 >= 960  # original default collapsed-sidebar composition
    left, first = (388,193) if split else (16,101)
    out = {}
    for label, top in (("overview",first), ("add",first+139), ("empty",first+340)):
        seed = (left+3, top+27)
        if frame.getpixel(seed) != FILL:
            raise ValueError(f"{label}: no expected surface at {seed}")
        changed = frame.copy()
        ImageDraw.floodfill(changed, seed, (255,0,255))
        box = ImageChops.difference(changed, frame).getbbox()
        if not box:
            raise ValueError(f"{label}: no connected fill")
        x0,y0,x1,y1 = box
        out[label] = [x0,y0,x1-1,y1-1]
    return out


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("reference", type=Path)
    parser.add_argument("native", type=Path)
    args = parser.parse_args()
    with Image.open(args.reference) as a, Image.open(args.native) as b:
        if a.size != b.size:
            parser.error("frames must have the same size")
        original, candidate = array_boxes(a.convert("RGB")), array_boxes(b.convert("RGB"))
    errors = {label: [y-x for x,y in zip(box,candidate[label])] for label,box in original.items()}
    print(json.dumps({"reference":original,"native":candidate,"edge_delta_px":errors}, separators=(",",":")))
    if any(abs(edge)>2 for delta in errors.values() for edge in delta):
        raise SystemExit(1)


if __name__ == "__main__":
    main()
