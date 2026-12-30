#!/usr/bin/env python3
"""Verify untouched shipping Compose M11 fixtures, never inspect a GPUI runtime."""
import argparse
import hashlib
import sys
from pathlib import Path
from PIL import Image

FILES = {
    "search-no-results": ["search-no-results.png"],
    "startup-wait": ["startup-wait.png", "startup-wait-128ms.png", "startup-wait-832ms.png"],
    "startup-wait-narrow": ["startup-wait-narrow.png"],
    "settings-playback": ["settings-playback.png"],
}
ARCS = {
    "startup-wait.png": (497, 350, 504, 367),
    "startup-wait-128ms.png": (514, 342, 521, 348),
    "startup-wait-832ms.png": (497, 344, 507, 369),
    "startup-wait-narrow.png": (345, 350, 352, 367),
}


def box(im, roi, test):
    x0, y0, x1, y1 = roi
    pts = [(x,y) for y in range(y0,y1) for x in range(x0,x1) if test(im.getpixel((x,y)))]
    if not pts:
        return None
    return (min(x for x,y in pts), min(y for x,y in pts), max(x for x,y in pts)+1, max(y for x,y in pts)+1)


def near(actual, expected, label):
    assert actual and all(abs(x-y) <= 1 for x,y in zip(actual,expected)), f"{label}: {actual}, expected {expected}"


def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("root",type=Path)
    parser.add_argument("modes",nargs="*")
    parser.add_argument("--expect-hashes",type=Path)
    args=parser.parse_args()
    modes=args.modes or list(FILES)
    hashes={}
    if args.expect_hashes:
        for line in args.expect_hashes.read_text().splitlines():
            sha, name = line.split(maxsplit=1)
            hashes[name.removeprefix("*")] = sha
    for mode in modes:
        for name in FILES.get(mode, ()):
            f=args.root/name
            with Image.open(f) as raw:
                im=raw.convert("RGB")
            assert im.getpixel((0,0)) == (13,13,13), f"{name}: background changed"
            light=lambda c:min(c)>=205
            if name in ARCS:
                w=720 if "narrow" in name else 1024
                assert im.size==(w,576),name
                center=w//2
                near(box(im,(center-100,245,center+101,324),lambda c:min(c)>=38),
                     (center-77,264,center+78,313),name+" wordmark")
                near(box(im,(center-27,328,center+27,390),lambda c:min(c)>=38),ARCS[name],name+" arc")
            elif mode=="search-no-results":
                assert im.size==(1024,576),name
                near(box(im,(88,146,1010,241),lambda c:c==(26,26,26)),(92,150,1000,236),name+" card")
                near(box(im,(98,162,315,198),light),(112,173,261,186),name+" title")
                near(box(im,(94,78,180,114),light),(102,90,158,105),name+" typed query")
            elif mode=="settings-playback":
                assert im.size==(1100,860),name
                near(box(im,(426,110,620,153),light),(439,120,549,145),name+" header")
                near(box(im,(384,160,1064,817),lambda c:c==(26,26,26)),(389,167,1059,812),name+" card")
                for i in range(9):
                    y=179+i*72
                    assert box(im,(404,y,742,y+23),light),f"{name}: row {i+1} absent"
            sha=hashlib.sha256(f.read_bytes()).hexdigest()
            if hashes:
                assert hashes.get(name)==sha,(name,sha,hashes.get(name))
            print(f"{sha}  {name}")


if __name__=="__main__":
    try:
        main()
    except (AssertionError, OSError) as exc:
        sys.exit(f"M11 packaged release fixture failed: {exc}")
