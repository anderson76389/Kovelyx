#!/usr/bin/env python3
"""Measure equivalent native and packaged Auth/Profile states without image scaling."""
import argparse
import hashlib
import json
from pathlib import Path
import sys
from PIL import Image, ImageChops

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from visual_pair import ink_bounds, max_channel
from compare import grayscale_ink

COMMON = {
    "brand-mark-ink": ((42, 154, 245, 90), 230),
    "brand-tagline-ink": ((45, 257, 480, 113), 235),
    "brand-caption-ink": ((45, 372, 440, 48), 130),
}
CASE = {
    "auth-signin": (dict(COMMON, **{
        "heading-ink": ((620, 0, 350, 44), 230),
        "subtitle-ink": ((620, 45, 350, 40), 125),
        "primary-fill": ((615, 241, 360, 77), 228),
        "guest-label-ink": ((655, 492, 275, 48), 227),
    }), "auth-signin-native"),
    "auth-password": (dict(COMMON, **{
        "email-ink": ((674, 114, 110, 30), 230),
        "masked-password-ink": ((674, 187, 105, 30), 230),
        "primary-fill": ((615, 241, 360, 77), 228),
    }), "auth-password-native"),
    "auth-signup": (dict(COMMON, **{
        "heading-ink": ((620, 7, 350, 52), 230),
        "subtitle-ink": ((620, 61, 350, 36), 125),
        "terms-ink": ((650, 252, 280, 38), 200),
        "primary-fill": ((615, 295, 360, 72), 215),
        "guest-label-ink": ((655, 466, 275, 46), 227),
    }), "auth-signup-native"),
    "profile-form-create": ({
        "heading-ink": ((65, 8, 320, 58), 230),
        "identity-card-fill": ((12, 72, 998, 266), [26, 26, 26]),
        "name-field-fill": ((29, 194, 965, 60), [34, 34, 34]),
        "url-field-fill": ((29, 415, 965, 87), [34, 34, 34]),
    }, "edit-profile"),
    "profile-form-edit": ({
        "heading-ink": ((65, 8, 320, 58), 230),
        "identity-card-fill": ((12, 72, 998, 266), [26, 26, 26]),
        "name-field-fill": ((29, 194, 965, 60), [34, 34, 34]),
        "url-field-fill": ((29, 415, 965, 87), [34, 34, 34]),
    }, "profile-form-edit-native"),
    "profile-pin": ({
        "dialog-fill": ((284, 50, 460, 480), [26, 26, 26]),
        "title-ink": ((380, 72, 268, 41), 230),
        "first-digit-ink": ((405, 206, 62, 64), 230),
        "zero-ink": ((480, 431, 64, 69), 230),
    }, "profile-pin-native"),
    "account-signout": ({
        "dialog-fill": ((284, 193, 460, 191), [26, 26, 26]),
        "title-ink": ((302, 219, 247, 39), 230),
        "confirm-fill": ((511, 296, 216, 62), 228),
    }, "account-signout-native"),
}


def measure(mode, reference, native):
    masks = CASE[mode][0]
    with Image.open(reference) as img, Image.open(native) as candidate:
        a, b = img.convert("RGB"), candidate.convert("RGB")
    if a.size != b.size or a.size != (1024, 576):
        raise ValueError(f"{mode}: expected unscaled 1024×576 originals ({a.size}, {b.size})")
    boxes = {}
    for key, (region, threshold) in masks.items():
        if isinstance(threshold, list):
            spec = {"id": key, "region": region, "target_rgb": threshold, "color_tolerance": 0}
            ab, bb = ink_bounds(a, spec), ink_bounds(b, spec)
        else:
            ab, bb = grayscale_ink(a, region, threshold), grayscale_ink(b, region, threshold)
        delta = [y - x for x, y in zip(ab, bb)] if ab and bb else None
        boxes[key] = {"reference_box": ab, "gpui_box": bb, "gpui_minus_reference_px": delta}
    errors = max_channel(ImageChops.difference(a, b))
    return {
        "screen": mode, "viewport_px": a.size, "boxes": boxes,
        "max_declared_edge_difference_px": 2,
        "geometry_within_budget": all(
            bool(v["gpui_minus_reference_px"] is not None and
                 max(map(abs, v["gpui_minus_reference_px"])) <= 2) for v in boxes.values()
        ),
        "raw_channel_difference_threshold": 16,
        "raw_changed_fraction": sum(errors.histogram()[17:]) / (a.width * a.height),
        "reference_sha256": hashlib.sha256(reference.read_bytes()).hexdigest(),
        "gpui_sha256": hashlib.sha256(native.read_bytes()).hexdigest(),
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("case", choices=CASE)
    parser.add_argument("release_png", type=Path)
    parser.add_argument("gpui_png", type=Path)
    args = parser.parse_args()
    result = measure(args.case,args.release_png,args.gpui_png)
    print(json.dumps(result,indent=2))
    return 0 if result["geometry_within_budget"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
