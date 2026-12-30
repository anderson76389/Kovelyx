#!/usr/bin/env python3
"""Measure the unmodified 1024x576 Home shelf fixture with its hero disabled."""
import argparse
import json
from pathlib import Path
from PIL import Image

def bounds(image, region, match):
    left, top, right, bottom = region
    pixels = image.load()
    points = [(x,y) for y in range(top,bottom) for x in range(left,right) if match(pixels[x,y])]
    if not points:
        raise ValueError(f"No painted pixels in {region}")
    return [min(x for x,y in points), min(y for x,y in points), max(x for x,y in points), max(y for x,y in points)]

def read(path):
    with Image.open(path) as raw:
        if raw.size != (1024,576):
            raise ValueError("Both original frames must use the 1024×576 fixture; do not resize for comparison.")
        image = raw.convert("RGB")
    ink = lambda rgb: min(rgb)>190 and max(rgb)-min(rgb)<20
    return {
        "poster_decoded_fill": bounds(image,(70,34,400,315),lambda rgb: rgb==(82,151,196)),
        "featured_heading_ink": bounds(image,(90,0,320,43),ink),
        "poster_title_ink": bounds(image,(90,315,320,348),ink),
    }

def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("release",type=Path); parser.add_argument("native",type=Path)
    parser.add_argument("--strict",action="store_true",help="Fail if any painted edge differs by more than two pixels.")
    args=parser.parse_args()
    ref,native=read(args.release),read(args.native)
    delta={k:[new-old for new,old in zip(native[k],ref[k])] for k in ref}
    passed=all(abs(value)<=2 for row in delta.values() for value in row)
    print(json.dumps({"inclusive_bounds":True,"viewport":[1024,576],"release":ref,"native":native,"delta":delta,"within_2px":passed},indent=2))
    if args.strict and not passed:
        raise SystemExit(1)

if __name__=="__main__":
    main()
