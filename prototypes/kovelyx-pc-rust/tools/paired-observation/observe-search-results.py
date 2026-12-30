#!/usr/bin/env python3
"""Separate numeric observation of one typed public Search state; never a release gate."""
import argparse
import hashlib
import importlib.util
import io
import json
import math
from pathlib import Path
import re
import subprocess
import sys
from PIL import Image

VIEW = (1024, 576)
REGION = (80, 65, 1010, 483)
EXPECTED_RELEASE = "1c207e4756ab0667755451a15966d8949e557ac68ed29ee72790c71e6903c308"
EXPECTED_BOXES = {
    "query-field": (85, 69, 1007, 123),
    "owl-query-ink": (101, 90, 126, 102),
    "clear-glyph-ink": (978, 90, 990, 102),
    "shelf-heading": (94, 160, 259, 173),
    "poster-fill": (92, 192, 268, 453),
    "poster-label": (93, 462, 213, 473),
}
EXPECTED_COMP = "cf6e98ecdfc9c05d1f6cd45e8a235d6772b3dcd6"


def expected_state(path):
    # Independent state sanity check on exact label ROIs of the unmodified raw
    # input. Crop-only OCR is not used to obtain comparison pixels.
    labels = [((94, 78, 180, 114), "owl"), ((84, 145, 320, 185), "featuredmovies"),
              ((85, 455, 271, 483), "owlintheforest")]
    with Image.open(path) as raw:
        for roi, expected in labels:
            buf = io.BytesIO()
            raw.crop(roi).save(buf, format="PNG")
            proc = subprocess.run(["tesseract", "stdin", "stdout", "-l", "eng", "--psm", "7"],
                                  input=buf.getvalue(), capture_output=True, timeout=10)
            # Do not log OCR text; only the known expected fixture strings and
            # boolean state validation are allowed outside the temporary run.
            if proc.returncode or re.sub("[^a-z]", "", proc.stdout.decode("utf-8").lower()) != expected:
                return False
    return True


def box(values):
    if (not isinstance(values, list) or len(values) != 4
        or any(type(v) is not int for v in values)
        or not (0 <= values[0] < values[2] <= VIEW[0] and 0 <= values[1] < values[3] <= VIEW[1])):
        raise ValueError("invalid box")
    return tuple(values)


def assess(metrics, release, native):
    if (metrics.get("viewport") != list(VIEW) or metrics.get("comparison_region") != list(REGION)
        or metrics.get("channel_difference_threshold") != 16
        or metrics.get("release_sha256") != release
        or metrics.get("native_sha256") != native
        or not isinstance(metrics.get("boxes"), dict)
        or set(metrics["boxes"]) != set(EXPECTED_BOXES)):
        raise ValueError("comparator identity or anchor contract mismatch")
    deltas = {}
    for name, reference_box in EXPECTED_BOXES.items():
        row = metrics["boxes"][name]
        left, right = box(row["reference_box"]), box(row["native_box"])
        if left != reference_box:
            raise ValueError("pinned original anchor changed")
        delta = [y-x for x,y in zip(left,right)]
        returned = row["native_minus_reference_px"]
        if (not isinstance(returned,list) or any(type(v) is not int for v in returned) or returned != delta):
            raise ValueError("inconsistent signed native-minus-reference edges")
        deltas[name] = delta
    fraction = metrics.get("scoped_changed_fraction")
    if type(fraction) not in (int,float) or not math.isfinite(fraction) or not 0 <= fraction <= 1:
        raise ValueError("invalid scoped RGB fraction")
    within = sum(max(map(abs, d)) <= 2 for d in deltas.values())
    return {"verified_observation": True, "fixture_state_confirmed": True,
            "viewport": list(VIEW), "comparison_region": list(REGION),
            "release_sha256": release, "native_sha256": native,
            "anchors": deltas, "anchors_within_2px": within, "anchor_count": len(deltas),
            "all_anchors_within_2px": within == len(deltas),
            "channel_difference_threshold": 16,
            "scoped_rgb_gt16_fraction": fraction, "scoped_pixel_fraction_cap": None,
            "strict_visual_gate": False}


def git_blob(data):
    return hashlib.sha1(f"blob {len(data)}\0".encode()+data).hexdigest()


def attempt(args, report):
    if args.native_fixture_exit != 0:
        report["reason"] = "documented_search_fixture_did_not_pass"
        return
    spec = importlib.util.spec_from_file_location("m11", args.tools / "check-m11-screen-matrix.py")
    m11 = importlib.util.module_from_spec(spec); spec.loader.exec_module(m11)
    run, epoch = m11.validate_run(args.native)
    src = args.reference / "search-results.png"
    target = run / "native-search-results.png"
    ref = m11.png_hash(src, VIEW)
    if ref != EXPECTED_RELEASE:
        report["reason"] = "pinned_release_hash_mismatch"
        return
    nat = m11.png_hash(target, VIEW, epoch)
    if nat == ref:
        report["reason"] = "native_equals_reference_input"
        return
    if not expected_state(src) or not expected_state(target):
        report["reason"] = "exact_synthetic_query_shelf_label_not_confirmed"
        return
    comparator = args.tools / "compare-search-results.py"
    if comparator.is_symlink() or not comparator.is_file() or git_blob(comparator.read_bytes()) != EXPECTED_COMP:
        report["reason"] = "pinned_search_results_comparator_mismatch"
        return
    metrics = m11.compare("compare-search-results.py", src, target)
    report.update(assess(metrics, ref, nat))
    report.pop("reason", None)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("tools",type=Path)
    parser.add_argument("reference",type=Path)
    parser.add_argument("native",type=Path)
    parser.add_argument("--native-fixture-exit",type=int,required=True,
                        help="Actual exit status from real_desktop_search_and_addon_management")
    args = parser.parse_args()
    report = {"scope":"typed public Search results observation only; separate from five-state strict gate",
              "verified_observation":False,"strict_visual_gate":False}
    try:
        attempt(args, report)
    except (OSError, ValueError, TypeError, KeyError, AttributeError, ImportError, subprocess.SubprocessError) as exc:
        # Fail closed for observation and never reveal arbitrary runtime paths/labels.
        report["reason"] = "missing_stale_or_invalid_input_or_comparator"
        report["error_type"] = type(exc).__name__
    print(json.dumps(report,indent=2))
    # No release gate or pass/fail promotion implied by an observation or absence.
    return 0


if __name__ == "__main__":
    sys.exit(main())
