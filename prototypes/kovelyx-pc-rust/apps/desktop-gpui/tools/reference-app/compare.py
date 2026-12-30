#!/usr/bin/env python3
"""Measure untouched same-state reference and GPUI images, with explicit component scope."""
import argparse
import hashlib
import json
from pathlib import Path
import sys
from PIL import Image, ImageChops, ImageStat

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from visual_pair import ink_bounds, max_channel


def grayscale_ink(image, region, minimum=231):
    x, y, w, h = region
    crop = image.crop((x, y, x + w, y + h))
    r, g, b = crop.split()
    mask = ImageChops.darker(ImageChops.darker(r, g), b).point(lambda v: 255 if v >= minimum else 0)
    box = mask.getbbox()
    return [box[0] + x, box[1] + y, box[2] + x, box[3] + y] if box else None


def profile_initial_ink(image, region):
    # The fixture specifies the same purple avatars for both implementations.
    # Neither the underlying backdrop nor the outline reaches this intensity.
    x, y, w, h = region
    r, _, b = image.crop((x, y, x + w, y + h)).split()
    mask = ImageChops.darker(r.point(lambda v: 255 if v > 123 else 0),
                             b.point(lambda v: 255 if v > 149 else 0))
    box = mask.getbbox()
    return [box[0] + x, box[1] + y, box[2] + x, box[3] + y] if box else None


# A low threshold on profile chrome isolates the avatar monogram without conflating
# a gradient-filled background with the foreground. Profile control borders differ
# in shape/color; their measured text is intentionally tracked separately.
CASES = {
    "shell": {
        "scope": (0, 175, 68, 401),
        "anchors": {
            "selected-pill": ((0, 179, 68, 50), 235),
            "search-icon": ((0, 232, 68, 56), 130),
            "library-icon": ((0, 288, 68, 56), 130),
            "settings-icon": ((0, 344, 68, 56), 130),
        },
    },
    "home": {
        "scope": (68, 0, 1024, 576),
        "anchors": {
            "hero-title": ((70, 310, 490, 80), 230),
            "hero-type": ((70, 393, 128, 42), 230),
            "details-button": ((70, 430, 200, 95), 230),
            "featured-heading": ((82, 542, 104, 34), 230),
            "immersive-icon": ((942, 20, 68, 72), 160),
        },
    },
    "details": {
        "scope": (0, 0, 1024, 576),
        "anchors": {
            "back-icon": ((26, 31, 50, 51), 200),
            "immersive-icon": ((947, 31, 52, 51), 200),
            "title": ((12, 405, 600, 106), 235),
            "synopsis": ((12, 505, 600, 44), 220),
        },
    },
    "details-tall": {
        "viewport": (1024, 860),
        "scope": (0, 0, 1024, 860),
        "anchors": {
            "back-icon": ((26, 31, 50, 51), 200),
            "immersive-icon": ((947, 31, 52, 51), 200),
            "title": ((12, 405, 600, 106), 235),
            "synopsis": ((12, 505, 600, 44), 220),
            "play-pill": ((24, 548, 465, 82), 231),
            "overflow-icon": ((487, 552, 68, 80), 210),
        },
    },
    "details-menu": {
        "viewport": (1024, 860),
        "scope": (24, 548, 555, 630),
        "anchors": {
            "play-pill": ((24, 548, 330, 82), 231),
            "watched-icon": ((356, 559, 56, 67), 210),
            "save-icon": ((425, 559, 55, 67), 210),
            "overflow-selected": ((487, 552, 68, 80), 230),
        },
    },
    "streams": {
        "scope": (0, 0, 1024, 576),
        "anchors": {
            "back-icon": ((26, 31, 50, 51), 200),
            "title": ((28, 230, 340, 104), 230),
            "all-selected": ((490, 80, 54, 49), 232),
            "provider-tab": ((548, 83, 140, 38), 206),
            "provider-section": ((441, 136, 250, 37), 205),
            "stream-title": ((440, 193, 241, 24), 218),
        },
    },
    "addons": {
        "scope": (68, 0, 1024, 576),
        "anchors": {
            "title": ((125, 10, 334, 57), 230),
            "overview-label": ((82, 67, 196, 30), 130),
            "overview-surface": ((80, 95, 933, 112), [26, 26, 26]),
            "add-addon-surface": ((80, 237, 933, 166), [26, 26, 26]),
            "installed-addons-surface": ((80, 430, 933, 139), [26, 26, 26]),
            "add-addon-label": ((82, 203, 260, 29), 130),
            "addon-url-placeholder": ((109, 268, 237, 34), 130),
            "installed-addons-label": ((82, 404, 254, 31), 130),
            "addon-name": ((172, 452, 365, 49), 230),
        },
    },
    "search": {
        "scope": (68, 0, 1024, 576),
        "anchors": {
            "title": ((82, 8, 205, 51), 230),
            "search-placeholder": ((95, 78, 328, 35), 125),
            "search-field-fill": ((75, 59, 939, 72), [34, 34, 34]),
            "poster-fill": ((81, 280, 230, 290), [82, 151, 196]),
            "discover-title": ((82, 150, 302, 53), 225),
            "type-filter": ((85, 211, 76, 33), 213),
            "catalog-filter": ((196, 211, 86, 33), 213),
        },
    },
    "library": {
        "scope": (68, 0, 1024, 576),
        "anchors": {
            "title": ((82, 8, 205, 50), 230),
            "saved-label": ((84, 66, 70, 24), 215),
            "sort-label": ((84, 112, 145, 33), 219),
            "movies-heading": ((82, 155, 141, 38), 220),
            "fixture-caption": ((82, 461, 200, 30), 210),
        },
    },
    "profiles": {
        "scope": (0, 0, 1024, 576),
        "anchors": {
            "wordmark": ((380, 90, 264, 75), 235),
            "headline": ((345, 165, 334, 57), 235),
            "first-avatar-initial": ((370, 244, 115, 115), "purple-initial"),
            "second-avatar-initial": ((540, 244, 115, 115), "purple-initial"),
            "first-profile-name": ((365, 363, 122, 49), 231),
            "second-profile-name": ((520, 363, 145, 49), 231),
            "manage-profiles-label": ((400, 416, 224, 36), 135),
        },
    },
}


def measure(case, reference_path, native_path, out, max_edge_error=2, write_diff=True):
    run = CASES[case]
    with Image.open(reference_path) as f, Image.open(native_path) as n:
        reference, native = f.convert("RGB"), n.convert("RGB")
    viewport = run.get("viewport", (1024, 576))
    if reference.size != native.size or reference.size != viewport:
        raise ValueError(f"{case}: expected unscaled {viewport}; got reference {reference.size}, GPUI {native.size}")
    diff = ImageChops.difference(reference, native)
    scope = run["scope"]
    scope_diff = diff.crop(scope)
    errors = max_channel(scope_diff)
    count = errors.width * errors.height
    histogram = errors.histogram()
    fraction = sum(histogram[17:]) / count
    anchors = {}
    for ident, (region, threshold) in run["anchors"].items():
        if threshold == "purple-initial":
            a = profile_initial_ink(reference, region)
            b = profile_initial_ink(native, region)
        elif isinstance(threshold, list):
            mask = {"id": ident, "region": region, "target_rgb": threshold, "color_tolerance": 0}
            a = ink_bounds(reference, mask)
            b = ink_bounds(native, mask)
        else:
            a = grayscale_ink(reference, region, threshold)
            b = grayscale_ink(native, region, threshold)
        delta = [v - u for u, v in zip(a, b)] if a and b else None
        anchors[ident] = {
            "reference_box": a, "gpui_box": b, "gpui_minus_reference_px": delta,
            "within_budget": delta is not None and max(map(abs, delta)) <= max_edge_error,
            "search_region_xywh": region, "mask": threshold,
        }
    report = {
        "screen": case, "viewport_px": reference.size, "scope_bounds": scope,
        "max_anchor_edge_error_px": max_edge_error, "channel_difference_threshold": 16,
        "scope_changed_fraction": fraction, "scope_any_difference_fraction": 1 - histogram[0] / count,
        "scope_mean_absolute_channel_difference": ImageStat.Stat(scope_diff).mean,
        "anchors": anchors,
        "geometry_within_budget": all(r["within_budget"] for r in anchors.values()),
        "reference_sha256": hashlib.sha256(reference_path.read_bytes()).hexdigest(),
        "gpui_sha256": hashlib.sha256(native_path.read_bytes()).hexdigest(),
    }
    out.mkdir(parents=True, exist_ok=True)
    (out / f"{case}.json").write_text(json.dumps(report, indent=2) + "\n")
    if write_diff:
        diff.crop(scope).point(lambda v: min(v * 4, 255)).save(out / f"{case}-difference-4x.png")
    return report


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("reference", type=Path, help="directory with official fixture output")
    parser.add_argument("gpui", type=Path, help="directory from tools/verify-desktop.sh")
    parser.add_argument("--out", required=True, type=Path)
    parser.add_argument("--case", choices=CASES, action="append", help="compare selected case(s); default: shell, profiles and home")
    parser.add_argument("--reports-only", action="store_true")
    args = parser.parse_args()
    passed = True
    native_stems = {
        "shell": "home", "profiles": "profiles-two",
        "details": "details-matched", "details-tall": "details-tall-matched", "details-menu": "details-menu-matched",
        "search": "search-parity", "addons": "addons-parity",
    }
    for case in args.case or ["shell", "profiles", "home"]:
        native = args.gpui / f"{native_stems.get(case, case)}.png"
        if case in {"details", "search", "addons"} and not native.is_file():
            native = args.gpui / f"{case}.png"
        result = measure(case, args.reference / f"{case}.png", native, args.out, write_diff=not args.reports_only)
        print(f"{case}: {result['scope_changed_fraction']:.2%} of scoped pixels differ; "
              f"geometry {'passed' if result['geometry_within_budget'] else 'failed'}")
        passed &= result["geometry_within_budget"]
    return 0 if passed else 1


if __name__ == "__main__":
    raise SystemExit(main())
