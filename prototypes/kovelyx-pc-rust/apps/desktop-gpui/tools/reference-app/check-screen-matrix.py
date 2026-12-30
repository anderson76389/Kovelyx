#!/usr/bin/env python3
"""Gate raw frames from ONE freshly executed verify-desktop.sh directory; never resize them."""
import argparse
import hashlib
import json
import math
import subprocess
import sys
from dataclasses import dataclass
from pathlib import Path
from PIL import Image

HERE = Path(__file__).resolve().parent
REFERENCE = HERE.parents[3] / "docs/gpui/reference-app"

@dataclass(frozen=True)
class Case:
    name: str
    script: str
    state: tuple
    release: str
    sha: str
    fresh: str
    anchors: int
    metric: str = ""
    cap: float = 0

CASES = (
    Case("home-shelf", "compare-home-shelf.py", (),
         "../native-poster-preview/compose-anchor.png", "d723df9221634550e00f074aecd55e8230145afc359bda37fc289d6940b6aef8", "hover-before.png", 3),
    Case("discover-genre", "compare-discover-menu.py", (),
         "release-discover-menu.png", "5844432169d97ebb01cbb374dda13cf705720f4ce60f5e5dd94c1581949a4706", "discover-menu-native.png", 7, "scoped_changed_fraction", .04),
    Case("series-one", "compare-series.py", ("series-season-one",),
         "release-series-season-one.png", "0a9fa12c064286e484dc6d4ec116f778669b682aee8ebf7c28872de03dfa40e9", "series-season-one-native.png", 9, "episode_region_changed_fraction", .03),
    Case("series-two", "compare-series.py", ("series-season-two",),
         "release-series-season-two.png", "414f6398e3efc4a4952bed7f1063e3ececce5772f4fbaf068907bf927526007d", "series-season-two-native.png", 9, "episode_region_changed_fraction", .04),
    Case("settings-watch", "compare-settings-navigation.py", ("wide-watch",),
         "release-settings-watch.png", "c65b8d611b3908bd445e66f46702ef84028ee900b61fc3f8db469ebc0dd54e7b", "settings-watch-native.png", 5, "scoped_changed_fraction", .04),
    Case("settings-narrow", "compare-settings-navigation.py", ("narrow-root",),
         "release-settings-narrow-no-switch.png", "24b7a50b3ba8d8f887f0d5d1ea039fbd98fa41f4c9c645a26a05bdca60af23da", "settings-compact.png", 2, "scoped_changed_fraction", .035),
)
# Independently enumerate the contract; changing an analyzer must not silently swap anchors.
ANCHORS = {
    'home-shelf': set('poster_decoded_fill featured_heading_ink poster_title_ink'.split()),
    'discover-genre': set('genre-chip-fill popover-fill checked-option-ink checkmark-ink second-option-ink third-option-ink visible-poster-fill'.split()),
    'series-one': set('section-title-ink selected-season-fill first-thumbnail-top-and-sides second-thumbnail-top-and-sides first-episode-title-ink first-episode-overview-ink first-episode-date-ink visible-progress-fill horizontal-scroll-thumb'.split()),
    'series-two': set('section-title-ink selected-season-fill first-thumbnail-top-and-sides second-thumbnail-top-and-sides first-episode-title-ink first-episode-overview-ink first-episode-date-ink unavailable-badge-fill horizontal-scroll-thumb'.split()),
    'settings-watch': set('sidebar-divider watch-active-indicator watch-icon-backplate watch-header-ink watch-rows-surface'.split()),
    'settings-narrow': set('settings-header-ink search-field-fill'.split()),
}
INK_EXCEPTIONS = {("settings-watch", "watch-header-ink"), ("settings-narrow", "settings-header-ink")}

def png_hash(path):
    if path.is_symlink() or not path.is_file():
        raise ValueError(f"missing raw PNG or symbolic link: {path}")
    with Image.open(path) as image:
        if image.format != "PNG":
            raise ValueError(f"expected a lossless raw PNG: {path}")
        image.verify()
    return hashlib.sha256(path.read_bytes()).hexdigest()

def assess(case, metrics):
    if case.name == "home-shelf":
        deltas = metrics["delta"]
    else:
        deltas = {key: value["native_minus_reference_px"] for key, value in metrics["boxes"].items()}
    if len(deltas) != case.anchors:
        raise ValueError(f"expected {case.anchors} declared anchors, found {len(deltas)}")
    expected = ANCHORS[case.name]
    if set(deltas) != expected:
        raise ValueError(f"anchor identity mismatch: missing={sorted(expected-set(deltas))}, unexpected={sorted(set(deltas)-expected)}")
    failures = []
    for key, edges in deltas.items():
        limit = 5 if (case.name, key) in INK_EXCEPTIONS else 2
        if not isinstance(edges, list) or len(edges) != 4 or any(type(v) is not int for v in edges):
            raise ValueError(f"invalid/missing four painted edges for {key}")
        if max(map(abs, edges)) > limit:
            failures.append(f"{key}: {edges} exceeds {limit}px")
    fraction = None
    if case.metric:
        fraction = metrics[case.metric]
        if type(fraction) not in (int, float) or not math.isfinite(fraction) or not 0 <= fraction <= 1:
            raise ValueError(f"invalid scoped pixel fraction: {fraction}")
        if fraction > case.cap:
            failures.append(f"{case.metric}: {fraction:.6f} exceeds {case.cap:.6f}")
    return {"anchors": deltas, "metric": case.metric or None, "fraction": fraction,
            "cap": case.cap if case.metric else None, "failures": failures}

def compare(case, directory):
    release = REFERENCE / case.release
    native = directory / case.fresh
    release_hash = png_hash(release)
    if release_hash != case.sha:
        raise ValueError("the pinned release frame's SHA-256 does not match")
    native_hash = png_hash(native)
    proc = subprocess.run([sys.executable, str(HERE / case.script), *case.state,
                           str(release), str(native)], text=True, capture_output=True, timeout=90)
    try:
        result = assess(case, json.loads(proc.stdout))
    except (ValueError, KeyError) as err:
        raise ValueError(f"{err}; analyzer stderr: {proc.stderr[-400:]}") from err
    if proc.returncode:
        result["failures"].append(f"analyzer exited {proc.returncode}")
    return dict(result, native=case.fresh, native_sha256=native_hash, release_sha256=release_hash)

def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("fresh_run", type=Path, help="directory printed by tools/verify-desktop.sh")
    options = parser.parse_args()
    directory = options.fresh_run.resolve()
    if not directory.is_dir() or directory.is_relative_to(REFERENCE.parent.resolve()):
        parser.error("provide a fresh test-run directory, not committed reference artifacts")
    report = {}
    for case in CASES:
        try:
            report[case.name] = compare(case, directory)
        except (OSError, ValueError, KeyError, TypeError, subprocess.SubprocessError) as err:
            report[case.name] = {"failures": [str(err)]}
    print(json.dumps({"scope": "declared live states and regions only; not whole-app parity", "states": report}, indent=2))
    return int(any(state["failures"] for state in report.values()))

if __name__ == "__main__":
    sys.exit(main())
