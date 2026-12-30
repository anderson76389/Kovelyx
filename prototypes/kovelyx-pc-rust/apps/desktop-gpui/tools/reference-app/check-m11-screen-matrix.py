#!/usr/bin/env python3
"""Gate the Search and Playback settings states against the pinned installed Compose release."""
import argparse
import hashlib
import io
import json
import math
import os
import subprocess
import sys
from pathlib import Path

from PIL import Image

HERE = Path(__file__).resolve().parent
DOCS = HERE.parents[3] / "docs"
REFERENCE = DOCS / "gpui/native-m11-reference"
SEARCH = {
    "query-field-fill": (85,69,1007,123),
    "query-ink": (102,90,158,105),
    "clear-glyph": (978,90,990,102),
    "no-results-card-fill": (92,150,1000,236),
    "title-ink": (112,173,261,186),
    "support-ink": (112,202,646,217),
}
PLAYBACK = {
    "active-media-pill": (80,313,336,369),
    "active-media-backplate": (96,325,128,357),
    "media-caption": (142,335,187,347),
    "back-arrow": (400,124,406,136),
    "playback-header": (439,120,549,145),
    "playback-rows-surface": (389,167,1059,812),
    "player-title": (410,185,454,200),
    "player-subtitle": (410,206,656,219),
    "stream-selection-title": (409,257,535,269),
    "stream-selection-subtitle": (409,278,767,291),
    "up-next-title": (410,329,466,344),
    "up-next-subtitle": (410,350,784,363),
    "skip-segments-title": (409,401,519,416),
    "skip-segments-subtitle": (409,422,625,435),
    "player-interface-title": (410,473,525,488),
    "player-interface-subtitle": (409,494,785,507),
    "audio-title": (409,545,452,557),
    "audio-subtitle": (410,566,677,579),
    "subtitles-title": (409,617,475,629),
    "subtitles-subtitle": (410,638,632,651),
    "video-title": (409,689,451,701),
    "video-subtitle": (410,710,646,723),
    "p2p-title": (410,761,517,776),
    "p2p-subtitle": (409,782,660,795),
}
# Only known ink differences have an exception, only on the specified edges
# and signed side. A new or larger deviation does not inherit the exception.
PLAYBACK_INK = {
    "up-next-title": ((0,0,3,0), "title ink right edge"),
    "player-subtitle": ((0,0,86,0), "different truthful native copy"),
    "stream-selection-subtitle": ((0,0,-24,0), "same semantics, shorter ink"),
    "up-next-subtitle": ((0,0,-25,0), "same semantics, shorter ink"),
    "skip-segments-subtitle": ((0,0,29,0), "different truthful native copy"),
    "player-interface-subtitle": ((0,0,-71,0), "different truthful native copy"),
    "audio-subtitle": ((0,0,-95,0), "different truthful native copy"),
    "subtitles-subtitle": ((0,0,59,0), "different truthful native copy"),
    "video-subtitle": ((0,0,-89,0), "different truthful native copy"),
    "p2p-subtitle": ((0,0,-83,0), "different truthful native copy"),
}
EXTRA = {
    "search-no-results": ("5bfb5315823fd2e2a7da057b8f73b801a38057f839b059ea8f555b5c815e5619", (1024,576), "search-no-results-native.png", SEARCH, .035, (80,66,1009,239)),
    "settings-playback": ("126d844decd50d2ac6559dd68cb8f9cfc48354de0ffd29ffcecd660cd126141e", (1100,860), "settings-playback-root-native.png", PLAYBACK, .046, (68,105,1065,815)),
}


def regular(path):
    if path.is_symlink() or not path.is_file() or path.stat().st_nlink != 1:
        raise ValueError(f"missing regular unlinked run artifact: {path.name}")
    return path.stat()


def png_hash(path, viewport, newer_than=None):
    info = regular(path)
    if newer_than is not None and info.st_mtime_ns < newer_than:
        raise ValueError(f"native PNG predates this run's generated media: {path.name}")
    if not 0 < info.st_size < 24 * 1024 * 1024:
        raise ValueError(f"invalid PNG file size: {path.name}")
    image = path.read_bytes()
    try:
        with Image.open(io.BytesIO(image)) as raw:
            if raw.format != "PNG" or raw.size != viewport or getattr(raw, "n_frames", 1) != 1:
                raise ValueError(f"{path.name}: expected a single raw PNG at {viewport}")
            raw.verify()
    except Image.DecompressionBombError as exc:
        raise ValueError(f"{path.name}: invalid image dimensions") from exc
    return hashlib.sha256(image).hexdigest()


def validate_run(path):
    if path.is_symlink() or not path.is_dir():
        raise ValueError("use the freshly created native run directory, not a symlink")
    path = path.resolve()
    if path.is_relative_to(DOCS.resolve()):
        raise ValueError("committed or archived reference screenshots are not native run evidence")
    for folder in ("config", "cache"):
        child = path / folder
        if child.is_symlink() or not child.is_dir():
            raise ValueError(f"isolated native run is missing its {folder} directory")
    # verify-desktop.sh generates the clip synchronously before running the native suite.
    # This rejects standalone archived, linked and stale inputs; timestamps are not
    # cryptographic attestation against somebody rewriting an entire input directory.
    return path, regular(path / "clip.mp4").st_mtime_ns


def strict_box(values, viewport, context):
    if not isinstance(values, (tuple, list)) or len(values) != 4 or any(type(v) is not int for v in values):
        raise ValueError(f"{context}: absent or invalid four-edge geometry")
    x0, y0, x1, y1 = values
    if not (0 <= x0 < x1 <= viewport[0] and 0 <= y0 < y1 <= viewport[1]):
        raise ValueError(f"{context}: geometry outside the pinned viewport")
    return tuple(values)


def assess(metrics, anchors, viewport, region, cap, release_sha, native_sha, *, playback=False):
    measured_view = metrics.get("viewport") if isinstance(metrics, dict) else None
    if measured_view != list(viewport) or any(type(v) is not int for v in measured_view):
        raise ValueError("missing or mismatched viewport in analyzer")
    if metrics.get("reference_sha256") != release_sha or metrics.get("native_sha256") != native_sha:
        raise ValueError("analyzer did not measure the verified input pair")
    if strict_box(metrics.get("comparison_region"), viewport, "comparison region") != region:
        raise ValueError("comparison region changed")
    if type(metrics.get("channel_difference_threshold")) is not int or metrics["channel_difference_threshold"] != 16:
        raise ValueError("pixel metric threshold changed")
    boxes = metrics.get("boxes")
    if not isinstance(boxes, dict) or set(boxes) != set(anchors):
        actual = set(boxes) if isinstance(boxes, dict) else set()
        raise ValueError(f"unexpected anchor set; missing={sorted(set(anchors)-actual)}, extra={sorted(actual-set(anchors))}")
    fields = ("reference_box","native_box","native_minus_reference_px")
    failures, result, known = [], {}, {}
    for key, pinned in anchors.items():
        slot = boxes[key]
        if not isinstance(slot, dict):
            raise ValueError(f"{key}: invalid analyzer anchor")
        r = strict_box(slot.get(fields[0]), viewport, key)
        n = strict_box(slot.get(fields[1]), viewport, key)
        if r != pinned:
            raise ValueError(f"{key}: pinned release anchor changed")
        delta = [b-a for a,b in zip(r,n)]
        supplied = slot.get(fields[2])
        if not isinstance(supplied, list) or supplied != delta or any(type(v) is not int for v in supplied):
            raise ValueError(f"{key}: inconsistent analyzer deltas")
        allowance, reason = PLAYBACK_INK.get(key, ((0,0,0,0), None)) if playback else ((0,0,0,0), None)
        ranges = [(min(-2,v), max(2,v)) for v in allowance]
        result[key] = delta
        if reason:
            known[key] = {"reason": reason, "signed_limits": ranges, "delta": delta}
        if not all(lo <= d <= hi for d,(lo,hi) in zip(delta,ranges)):
            failures.append(f"{key}: signed delta {delta} outside {ranges}")
    fraction = metrics.get("scoped_changed_fraction")
    if type(fraction) not in (int,float) or not math.isfinite(fraction) or not 0 <= fraction <= 1:
        raise ValueError("missing or invalid scoped pixel fraction")
    if fraction > cap:
        failures.append(f"scoped RGB fraction {fraction:.6f} exceeds {cap:.6f}")
    return {
        "viewport": viewport, "comparison_region": region, "native_sha256": native_sha,
        "release_sha256": release_sha, "anchors": result, "scoped_rgb_gt16_fraction": fraction,
        "scoped_fraction_cap": cap, "strict_all_anchors_within_2px": all(max(map(abs,v)) <= 2 for v in result.values()),
        "documented_ink_differences_not_parity": known, "failures": failures,
    }


def compare(script, *args):
    raw = subprocess.run(
        [sys.executable, str(HERE / script), *map(os.fspath, args)], capture_output=True,
        text=True, timeout=90, check=False,
    )
    if raw.returncode:
        raise ValueError(f"analyzer failed ({raw.returncode}): {raw.stderr[-500:].strip()}")
    return json.loads(raw.stdout)


def measure(path):
    directory, epoch = validate_run(path)
    report = {}
    seen = set()
    def pair(name, native_name, view, expected):
        release = png_hash(REFERENCE / f"{name}.png", view)
        if release != expected:
            raise ValueError(f"{name}: pinned installed release SHA-256 mismatch")
        native = png_hash(directory / native_name, view, epoch)
        if native == release or native in seen:
            raise ValueError(f"{name}: release/duplicate image substituted for native state")
        seen.add(native)
        return release, native

    for name,(expected,view,native_name,anchors,cap,region) in EXTRA.items():
        try:
            pair_hashes = pair(name,native_name,view,expected)
            result = compare(f"compare-{name}.py", REFERENCE / f"{name}.png", directory / native_name)
            report[name] = assess(result, anchors, view, region, cap, *pair_hashes, playback=name=="settings-playback")
        except (OSError, ValueError, subprocess.SubprocessError) as exc:
            report[name] = {"failures":[str(exc)]}
    return report


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("fresh_run", type=Path, help="directory printed by tools/verify-desktop.sh")
    args = parser.parse_args()
    try:
        states = measure(args.fresh_run)
    except (OSError, ValueError) as exc:
        states = {"input": {"failures": [str(exc)]}}
    passed = not any(state["failures"] for state in states.values())
    print(json.dumps({
        "scope": "Search and Playback settings on Linux GPUI offscreen fixtures, no whole-screen/app, text, OS runtime, or pixel parity claim",
        "result": "measured_layout_regression_gate_passed" if passed else "failed",
        "states": states,
    }, indent=2))
    return 0 if passed else 1


if __name__ == "__main__":
    sys.exit(main())
