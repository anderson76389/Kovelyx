#!/usr/bin/env python3
"""Aggregate independent Nuvio offscreen process runs without performance pass thresholds."""
import argparse
import json
import math
from pathlib import Path
import statistics

CASES = ("fresh-empty", "seeded")
STARTUP = ("platform_ready_ms", "window_ready_ms", "first_draw_ms", "settled_home_ms",
           "first_settled_home_draw_ms", "first_settled_home_readback_ms")

def numbers(values):
    actual = [v for v in values if v is not None]
    if not all(type(v) in (int, float) and math.isfinite(v) and v >= 0 for v in actual):
        raise ValueError(f"invalid numeric sample: {actual}")
    return sorted(actual)

def summarize(values):
    actual = numbers(values)
    return {
        "n": len(actual),
        "median": statistics.median(actual) if actual else None,
        "p95_nearest_rank": actual[math.ceil(0.95 * len(actual)) - 1] if actual else None,
    }

def validate(report, case):
    if (report["schema"], report["case"], report["os"], report["closed_window"]) != (2, case, "linux", True):
        raise ValueError("unexpected schema, startup case, platform or teardown outcome")
    marks = [report[k] for k in STARTUP]
    if len(numbers(marks)) != len(STARTUP) or numbers(marks) != marks:
        raise ValueError("startup marks out of order or incomplete")
    if (report["first_artwork_draw_ms"] is None) != (case == "fresh-empty"):
        raise ValueError("artwork readiness does not match fixture case")
    if not 1 <= len(report["cycles"]) <= 200:
        raise ValueError("missing or oversized navigation cycles")
    base_depth = report["starting_state"]["back_depth"]
    for index, row in enumerate(report["cycles"], 1):
        if row["iteration"] != index or row["state"]["back_depth"] != base_depth:
            raise ValueError("missing navigation cycle or back stack did not restore")
        numbers([row["cycle_wall_ms"], row["process"]["rss_bytes"], row["process"]["cpu_ms_since_phase_start"]])
    return report

def group(runs):
    output = {"runs": len(runs)}
    output["startup_home_readback_ms"] = summarize([r["first_settled_home_readback_ms"] for r in runs])
    output["startup_home_draw_ms"] = summarize([r["first_settled_home_draw_ms"] for r in runs])
    output["seeded_first_artwork_draw_ms"] = summarize([r["first_artwork_draw_ms"] for r in runs])
    # Each run contributes its median; large iteration counts do not give one launch more votes.
    output["per_run_median_cycle_wall_ms"] = summarize([
        statistics.median(c["cycle_wall_ms"] for c in r["cycles"]) for r in runs
    ])
    output["first_cycle_wall_ms"] = summarize([r["cycles"][0]["cycle_wall_ms"] for r in runs])
    output["last_cycle_wall_ms"] = summarize([r["cycles"][-1]["cycle_wall_ms"] for r in runs])
    output["startup_process_rss_bytes"] = summarize([r["after_startup_process"]["rss_bytes"] for r in runs])
    output["post_idle_process_rss_bytes"] = summarize([r["after_idle_process"]["rss_bytes"] for r in runs])
    output["per_run_max_navigation_rss_bytes"] = summarize([
        max(numbers([c["process"]["rss_bytes"] for c in r["cycles"]]), default=None) for r in runs
    ])
    return output

def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("root", type=Path)
    opt = parser.parse_args()
    output = {"method": "Linux headless process reports; no comparator or GPU claim", "cases": {}}
    try:
        cases = {}
        for case in CASES:
            paths = sorted(opt.root.glob(f"{case}-*/navigation-performance.json"))
            cases[case] = [validate(json.loads(f.read_text()), case) for f in paths]
        if not cases["seeded"] or len(cases["seeded"]) != len(cases["fresh-empty"]):
            raise ValueError("need matching independent fresh-empty and seeded report sets")
        outputs = list(cases["seeded"]) + list(cases["fresh-empty"])
        if len({(r["arch"], r["debug_assertions"], r["cpu_ticks_hz"], tuple(r["viewport_px"]),
                  r["scale"], len(r["cycles"])) for r in outputs}) != 1:
            raise ValueError("inconsistent build mode/host/viewport/iteration contract")
        output["cases"] = {case: group(runs) for case, runs in cases.items()}
    except (ValueError, KeyError, TypeError, OSError) as exc:
        parser.exit(1, f"Application profile report rejected: {exc}\n")
    print(json.dumps(output, indent=2))

if __name__ == "__main__":
    main()
