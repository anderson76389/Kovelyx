#!/usr/bin/env python3
"""The actual 0.1.44-beta Addons delete modal; rect edges are half-open."""
import argparse
import hashlib
import json
from pathlib import Path
from PIL import Image, ImageChops

PHASES = ("before", "open", "dismissed")
SIZE = (1024, 860)
ROI = (232, 350, 792, 511)

def stages(root, prefix):
    images = {}
    for phase in PHASES:
        with Image.open(root / f"{prefix}-{phase}.png") as source:
            if source.size != SIZE:
                raise ValueError(f"{phase}: expected {SIZE}, got {source.size}")
            images[phase] = source.convert("RGB")
    return images

def exact(im, box, color, name):
    patch = im.crop(box)
    solid = Image.new("RGB", patch.size, color)
    diff = ImageChops.difference(patch, solid)
    result = diff.point(lambda channel: 255 if not channel else 0)
    mask = ImageChops.multiply(ImageChops.multiply(result.getchannel("R"), result.getchannel("G")), result.getchannel("B"))
    bounds = mask.getbbox()
    if bounds is None:
        raise ValueError(f"missing painted {name}")
    return tuple(v + box[i % 2] for i, v in enumerate(bounds))

def measure(images):
    before, opened, dismissed = (images[p] for p in PHASES)
    # Samples lie away from buttons/labels/focus, but include bright underlying surfaces.
    # Must actually dim the underlying scene when open and restore it on dismissal.
    for pt in [(95,10), (200,140), (512,431), (954,344)]:
        first, modal, last = (im.getpixel(pt) for im in (before, opened, dismissed))
        if last != first:
            raise ValueError(f"dismissed canvas did not restore underlying pixel at {pt}")
        if pt != (512,431) and not sum(modal) + 10 < sum(first):
            raise ValueError(f"missing actual modal scrim at {pt}")
    horizontal = exact(opened, (210,400,815,428), (26,26,26), "panel horizontal")
    vertical = exact(opened, (508,335,515,525), (26,26,26), "panel vertical")
    return {
        "panelFill": (horizontal[0], vertical[1], horizontal[2], vertical[3]),
        "titleSolidInk": exact(opened, (242,363,435,400), (245,247,248), "title solid ink"),
        "bodySolidInk": exact(opened, (242,399,515,432), (184,190,197), "body solid ink"),
        "secondaryFill": exact(opened, (240,434,513,502), (42,42,42), "No fill"),
        "destructiveFill": exact(opened, (512,434,785,502), (227,106,138), "Yes fill"),
    }

def strict(reference, native):
    return [f"{name}: pinned={a}, measured={native[name]}" for name,a in reference.items()
            if any(abs(x - y) > 2 for x, y in zip(a, native[name], strict=True))]

def scoped_fraction(a,b):
    maps=ImageChops.difference(a.crop(ROI),b.crop(ROI)).split()
    union=ImageChops.lighter(ImageChops.lighter(*maps[:2]),maps[2])
    return sum(union.histogram()[17:])/(union.width*union.height)

def check_pins(root):
    pins = {}
    for row in (root / "RAW-REFERENCE-SHA256SUMS").read_text().splitlines():
        sha,name = row.split()
        pins[name] = sha
    for phase in PHASES:
        name=f"addons-delete-{phase}.png"
        if hashlib.sha256((root/name).read_bytes()).hexdigest() != pins[name]:
            raise ValueError(f"reference checksum mismatch: {name}")

def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("reference", type=Path)
    parser.add_argument("native", type=Path, nargs="?")
    args=parser.parse_args()
    try:
        check_pins(args.reference)
        refs=stages(args.reference,"addons-delete")
        base=measure(refs)
        report={"pinned":base}
        failures=[]
        if args.native:
            native=stages(args.native,"addons-delete-native")
            actual=measure(native)
            failures=strict(base,actual)
            report.update(native=actual, failures=failures, diagnostic_rgb_gt16=scoped_fraction(refs["open"],native["open"]))
        print(json.dumps(report,indent=2))
    except (OSError,ValueError,KeyError) as err:
        parser.exit(1,f"{err}\n")
    return bool(failures)
if __name__=="__main__":
    raise SystemExit(main())
