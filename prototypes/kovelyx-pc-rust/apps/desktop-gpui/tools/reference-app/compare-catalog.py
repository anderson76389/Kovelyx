#!/usr/bin/env python3
"""Measure the original CatalogScreen and native GPUI at matching viewport sizes."""
import argparse
import json
from pathlib import Path
from PIL import Image, ImageChops


def glyph_bounds(image, top, end, left, right, threshold):
    points = [
        (x, y)
        for y in range(top, end)
        for x in range(left, right)
        if max(image.getpixel((x, y))) >= threshold
    ]
    if not points:
        raise ValueError(f"No visible glyphs in {left},{top}–{right},{end}")
    return [
        min(x for x, _ in points), min(y for _, y in points),
        max(x for x, _ in points), max(y for _, y in points),
    ]


def anchors(image):
    pad = 32 if image.width >= 1440 else 28
    x = pad + 24
    background = image.getpixel((0, 0))

    def solid_rows(start, end):
        # The synthetic no-art surface is flat; sample away from its centered title.
        return [
            y for y in range(start, min(end, image.height))
            if image.getpixel((x, y)) != background
            and len({image.getpixel((xx, y)) for xx in range(x, x + 12)}) == 1
        ]

    poster = solid_rows(176, 230)[0]
    second = solid_rows(poster + 280, poster + 340)[0]
    y = poster + 18
    pitch_x = next(
        xi - pad for xi in range(pad + 177, min(pad + 230, image.width))
        if image.getpixel((xi, y)) == image.getpixel((x, y))
    )
    poster_left = next(
        xi for xi in range(0, pad + 20) if image.getpixel((xi, y)) == image.getpixel((x, y))
    )
    return {
        "back_glyph": glyph_bounds(image, 32, 80, pad, pad + 48, 100),
        "title_glyph": glyph_bounds(image, 96, 142, pad, pad + 300, 100),
        "subtitle_glyph": glyph_bounds(image, 143, 175, pad, pad + 250, 100),
        "first_poster_top": poster,
        "first_poster_left": poster_left,
        "horizontal_pitch": pitch_x,
        "vertical_pitch": second - poster,
        "empty_poster_rgb": image.getpixel((x, y)),
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("reference", type=Path)
    parser.add_argument("native", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--assert-grid", action="store_true", help="Fail if default empty poster anchors diverge by over 2 px")
    args = parser.parse_args()
    args.output.mkdir(parents=True, exist_ok=True)
    results = {}
    for size in ("1024x576", "1440x900"):
        filename = f"catalog-{size}.png"
        a = Image.open(args.reference / filename).convert("RGB")
        b = Image.open(args.native / filename).convert("RGB")
        expected = tuple(map(int, size.split("x")))
        if a.size != expected or b.size != expected:
            raise ValueError(f"{filename}: input sizes did not match {expected}")
        delta = ImageChops.difference(a, b)
        mae = sum((i % 256) * value for i, value in enumerate(delta.histogram())) / (expected[0]*expected[1]*3)
        ref, native = anchors(a), anchors(b)
        results[size] = {"reference": ref, "native": native, "mean_abs_rgb_delta": round(mae, 3)}
        if args.assert_grid:
            for name in ("first_poster_top", "first_poster_left", "horizontal_pitch", "vertical_pitch"):
                if abs(ref[name] - native[name]) > 2:
                    raise ValueError(f"{size} {name}: reference {ref[name]}, native {native[name]}")
        pair = Image.new("RGB", (a.width * 2, a.height))
        pair.paste(a, (0, 0))
        pair.paste(b, (a.width, 0))
        pair.save(args.output / filename)
    (args.output / "catalog-metrics.json").write_text(json.dumps(results, indent=2) + "\n", encoding="utf-8")
    print(json.dumps(results, indent=2))


if __name__ == "__main__":
    main()
