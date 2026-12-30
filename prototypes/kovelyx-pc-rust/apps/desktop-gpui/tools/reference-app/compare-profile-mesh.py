#!/usr/bin/env python3
"""Compare mesh colors from raw full app frames away from profile content."""
import argparse
import hashlib
import json
from pathlib import Path
from PIL import Image, ImageChops

PHASES = ("idle", "256ms", "end", "return")
REGIONS = ((0, 0, 310, 460), (715, 0, 1024, 460), (0, 480, 1024, 576))
SAMPLES = ((12, 12), (140, 96), (320, 180), (930, 90), (700, 400), (500, 550))


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def measure(a, b):
    hist = [0] * 256
    channel_sums = [0, 0, 0]
    for roi in REGIONS:
        diff = ImageChops.difference(a.crop(roi), b.crop(roi))
        r, g, blue = diff.split()
        magnitudes = ImageChops.lighter(r, ImageChops.lighter(g, blue)).histogram()
        hist = [x + y for x, y in zip(hist, magnitudes)]
        for i, channel in enumerate((r, g, blue)):
            channel_sums[i] += sum(level * count for level, count in enumerate(channel.histogram()))
    count = sum(hist)
    return {
        "pixels": count, "rgb_mae": [s / count for s in channel_sums],
        "fraction_any_channel_diff_over_4": sum(hist[5:]) / count,
        "fraction_any_channel_diff_over_16": sum(hist[17:]) / count,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("reference", type=Path)
    parser.add_argument("native", type=Path, nargs="?")
    args = parser.parse_args()
    reports = {}
    for phase in PHASES:
        ref = args.reference / f"release-profiles-hover-{phase}.png"
        a = Image.open(ref).convert("RGB")
        assert a.size == (1024, 576)
        row = reports[phase] = {
            "reference_sha256": digest(ref),
            "reference_samples": [a.getpixel(p) for p in SAMPLES],
        }
        if args.native:
            native = args.native / f"native-profiles-hover-{phase}.png"
            b = Image.open(native).convert("RGB")
            assert a.size == b.size
            row.update(native_sha256=digest(native), native_samples=[b.getpixel(p) for p in SAMPLES],
                       comparison=measure(a, b))
    report = {"mesh_regions": REGIONS, "sample_xy": SAMPLES, "phases": reports}
    if args.native:
        idle = Image.open(args.native / "native-profiles-hover-idle.png").convert("RGB")
        returned = Image.open(args.native / "native-profiles-hover-return.png").convert("RGB")
        report["native_idle_vs_return"] = {
            "full_frame_rgb_difference_box": ImageChops.difference(idle, returned).getbbox(),
            "mesh_comparison": measure(idle, returned),
        }
        reduced = args.native / "native-profiles-hover-reduced.png"
        if reduced.is_file():
            end = args.native / "native-profiles-hover-end.png"
            report["native_reduced_vs_settled"] = {
                "reduced_sha256": digest(reduced),
                "settled_sha256": digest(end),
                "raw_frames_byte_identical": digest(reduced) == digest(end),
            }
    print(json.dumps(report, indent=2))


if __name__ == "__main__":
    main()
