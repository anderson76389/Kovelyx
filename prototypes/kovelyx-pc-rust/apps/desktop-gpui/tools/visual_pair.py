"""Measure equal-state, equal-size reference/native captures; never resize to force a match."""
import argparse
import json
from pathlib import Path

from PIL import Image, ImageChops, ImageDraw, ImageStat


def max_channel(rgb):
    r, g, b = rgb.split()
    return ImageChops.lighter(ImageChops.lighter(r, g), b)


def ink_bounds(image, anchor):
    """Integer pixel box, right/bottom exclusive; None for a missing element."""
    x, y, w, h = anchor["region"]
    if min(x, y) < 0 or min(w, h) <= 0 or x + w > image.width or y + h > image.height:
        raise ValueError(f"{anchor['id']}: search region is outside the viewport")
    rgb = anchor["target_rgb"]
    tolerance = anchor["color_tolerance"]
    if len(rgb) != 3 or not all(isinstance(v, int) and 0 <= v <= 255 for v in [*rgb, tolerance]):
        raise ValueError(f"{anchor['id']}: invalid RGB anchor")
    crop = image.crop((x, y, x + w, y + h))
    d = ImageChops.difference(crop, Image.new("RGB", crop.size, tuple(rgb)))
    mask = max_channel(d).point(lambda n: 255 if n <= tolerance else 0)
    if "exclude_y" in anchor:
        top, bottom = anchor["exclude_y"]
        if top <= bottom:
            ImageDraw.Draw(mask).rectangle((0, top - y, w, bottom - y), fill=0)
    bounds = mask.getbbox()
    return [bounds[0] + x, bounds[1] + y, bounds[2] + x, bounds[3] + y] if bounds else None


def measure_pair(reference, native, manifest):
    expected = tuple(manifest["viewport_px"])
    if reference.size != native.size or reference.size != expected:
        raise ValueError(f"unmatched viewport: expected {expected}, reference {reference.size}, GPUI {native.size}")
    if not manifest.get("screen") or not manifest.get("state") or not manifest.get("anchors"):
        raise ValueError("screen, fixture state and at least one measured anchor are required")
    budget = float(manifest.get("max_edge_error_px", 2))
    channel_budget = manifest.get("pixel_threshold", 16)
    if not 0 <= budget <= max(expected) or not isinstance(channel_budget, int) or not 0 <= channel_budget <= 255:
        raise ValueError("invalid error budget")
    reference, native = reference.convert("RGB"), native.convert("RGB")
    difference = ImageChops.difference(reference, native)
    errors = max_channel(difference)
    changed = sum(errors.histogram()[channel_budget + 1:])
    count = reference.width * reference.height
    report = {"screen": manifest["screen"], "state": manifest["state"], "viewport_px": list(expected),
              "pixel_threshold": channel_budget, "changed_pixels": changed, "changed_fraction": changed / count,
              "mean_abs_rgb": ImageStat.Stat(difference).mean, "max_edge_error_px": budget, "anchors": {}}
    passed = True
    for anchor in manifest["anchors"]:
        name = anchor["id"]
        if not name or name in report["anchors"]:
            raise ValueError(f"duplicate or empty anchor id: {name}")
        a, b = ink_bounds(reference, anchor), ink_bounds(native, anchor)
        result = {"reference_box": a, "gpui_box": b}
        if a is None or b is None:
            result["within_budget"] = False
        else:
            edges = [v - u for u, v in zip(a, b)]
            result.update(edge_delta=edges, size_delta=[edges[2] - edges[0], edges[3] - edges[1]],
                          center_delta=[(edges[0] + edges[2]) / 2, (edges[1] + edges[3]) / 2],
                          within_budget=max(map(abs, edges)) <= budget)
        passed &= result["within_budget"]
        report["anchors"][name] = result
    report["geometry_within_budget"] = passed
    # A pixel fraction is only an acceptance gate when declared for this fixture.
    if "max_changed_fraction" in manifest:
        limit = manifest["max_changed_fraction"]
        if not 0 <= limit <= 1:
            raise ValueError("max_changed_fraction must be between zero and one")
        report["max_changed_fraction"] = limit
        passed &= report["changed_fraction"] <= limit
    report["declared_checks_passed"] = passed
    return report, difference.point(lambda v: min(v * 4, 255))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("manifest", type=Path)
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    manifest = json.loads(args.manifest.read_text())
    folder = args.manifest.parent
    with Image.open(folder / manifest["reference"]) as ref, Image.open(folder / manifest["gpui"]) as app:
        report, diff = measure_pair(ref, app, manifest)
    args.out.mkdir(parents=True, exist_ok=True)
    (args.out / "metrics.json").write_text(json.dumps(report, indent=2) + "\n")
    diff.save(args.out / "difference-4x.png")
    print(f"{report['screen']} / {report['state']}: {report['changed_fraction']:.2%} of pixels exceed threshold; "
          f"geometry {'passed' if report['geometry_within_budget'] else 'failed'}")
    return 0 if report["declared_checks_passed"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
