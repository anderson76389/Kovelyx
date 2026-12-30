#!/usr/bin/env python3
"""Compare fresh public Search (no matches). Native tests check first window activation."""
import argparse
import importlib.util
import json
import sys
from pathlib import Path

def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("tools", type=Path)
    parser.add_argument("reference", type=Path)
    parser.add_argument("native", type=Path)
    args = parser.parse_args()
    spec = importlib.util.spec_from_file_location("m11", args.tools / "check-m11-screen-matrix.py")
    m11 = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(m11)
    # Use original assessor, fixed hashes, anchor sets and pixel caps without exemptions.
    m11.REFERENCE = args.reference.resolve()
    run, epoch = m11.validate_run(args.native)
    states, seen = {}, set()

    def pair(name, native_name, view, expected):
        ref = m11.png_hash(m11.REFERENCE / f"{name}.png", view)
        native = m11.png_hash(run / native_name, view, epoch)
        if ref != expected or native == ref or native in seen:
            raise ValueError("pinned reference or independent native input check failed")
        seen.add(native)
        return ref, native

    def assess_one(name, func):
        try:
            states[name] = func()
        except (OSError, ValueError, KeyError, TypeError) as exc:
            # Numeric receipts only: never copy analyzer messages or system paths.
            states[name] = {"failed_input": True, "failures": [type(exc).__name__]}

    name = "search-no-results"
    digest, view, native_name, anchors, cap, region = m11.EXTRA[name]

    def measure_search():
        hashes = pair(name, native_name, view, digest)
        metrics = m11.compare(f"compare-{name}.py", m11.REFERENCE / f"{name}.png", run / native_name)
        return m11.assess(metrics, anchors, view, region, cap, *hashes)

    assess_one(name, measure_search)
    passed = set(states) == {"search-no-results"} and not any(s["failures"] for s in states.values())
    print(json.dumps({"scope": "Fresh paired Search and native startup checks",
                      "passed": passed, "states": states}, indent=2))
    return 0 if passed else 1

if __name__ == "__main__":
    sys.exit(main())
