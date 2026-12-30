#!/usr/bin/env python3
"""Compare all eight genuine selector states. Preserve existing exact anchors, never hide open differences."""
import argparse
import json
from pathlib import Path
import subprocess
import sys

PHASES = ("collapsed", "capped", "replaced", "cleared")
VIEWPORTS = ("wide", "narrow")
# Every named anchor must always remain inside the original ±2 px per-edge budget.
# Other anchors use exactly the same budget and are reported separately until fixed.
ROW_REQUIRED = {"summary-count", "row-1-switch", "row-2-switch", "row-3-switch", "selector-fill"}
REQUIRED = {(vp, phase): (ROW_REQUIRED if phase != "collapsed" else
            ({"summary-count", "summary-chevron", "selector-fill"} if vp == "narrow" else set()))
            for vp in VIEWPORTS for phase in PHASES}


def validate(reports, require_all):
    if set(reports) != set(REQUIRED):
        raise ValueError("the eight release/native pairs are required")
    seen = set()
    states = {}
    all_count = matched_count = 0
    regressions = []
    for key, sample in reports.items():
        viewport, phase = key
        offsets = sample["native_minus_original_px"]
        if len(offsets) != (5 if phase == "collapsed" else 14):
            raise ValueError(f"{key}: incomplete measurements")
        if sample["native_sha256"] in seen:
            raise ValueError(f"{key}: repeated native frame")
        seen.add(sample["native_sha256"])
        target = {k for k, v in offsets.items() if isinstance(v, list) and len(v) == 4 and max(map(abs, v)) <= 2}
        missing = sorted(offsets.keys() - target)
        regressions += [f"{viewport}/{phase}/{k}" for k in sorted(REQUIRED[key] - target)]
        states[f"{viewport}/{phase}"] = dict(sample, passed=sorted(target), outside_or_missing=missing)
        all_count += len(offsets)
        matched_count += len(target)
    result = {"scope":"eight pinned selector states; selected Home separately verified by the native workflow",
              "per_edge_budget_px":2, "passed_anchors":matched_count, "total_anchors":all_count,
              "all_anchors_match":matched_count == all_count,
              "previously_matching_anchors_outside_budget":regressions, "states":states}
    return result, not regressions and (not require_all or matched_count == all_count)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("release", type=Path)
    parser.add_argument("native", type=Path)
    parser.add_argument("--require-all", action="store_true", help="fail whenever any anchor misses the release geometry")
    args = parser.parse_args()
    tool = Path(__file__).with_name("measure-hero-sources.py")
    reports = {}
    for vp in VIEWPORTS:
        for phase in PHASES:
            name = f"hero-sources-{vp}-{phase}"
            cmd = [sys.executable, "-B", str(tool), str(args.release),
                   "--viewport", vp, "--phase", phase,
                   "--native", str(args.native / f"{name}-native.png")]
            output = subprocess.run(cmd, check=True, stdout=subprocess.PIPE, text=True)
            reports[(vp,phase)] = json.loads(output.stdout)[f"{name}.png"]
    report, ok = validate(reports, args.require_all)
    print(json.dumps(report, indent=2))
    if not ok: raise SystemExit(1)


if __name__ == "__main__":
    main()
