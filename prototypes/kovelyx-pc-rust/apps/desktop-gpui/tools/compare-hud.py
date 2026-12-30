"""Measure the GPUI captures against the local 0.1.44-beta overlay, without network access."""

import argparse
import base64
import json
import math
import os
import shutil
import subprocess
from functools import partial
from pathlib import Path
from urllib.parse import urlsplit

from PIL import Image
from playwright.sync_api import sync_playwright

from visual_pair import measure_pair

APP = Path(__file__).resolve().parents[1]
OUT = Path(os.environ.get("NUVIO_HUD_CAPTURE_DIR", APP / "target/hud"))
# Git blobs from NuvioMedia/NuvioDesktop at e0625970a7e5770780c90afb5daf435492607394.
BLOBS = {
    "controls.html": "bfd388da5d4cd81da66a8364f54ce49e33e3ac8f",
    "controls.css": "f755492f198821e3c0ee29771f88e228a9876066",
    "controls.js": "78583f15225c65756634d871a96947dcca191731",
}
SELECTORS = ".header-button,#title,#seek,.action,.volume-button,#volumeSlider,#timeLabel"


def serve(route, *, reference_dir, fonts):
    name = Path(urlsplit(route.request.url).path).name
    if name == "controls.css":
        # Use locally supplied fonts when available.
        faces = ""
        for weight, style in [("400", "regular"), ("600", "semibold"), ("700 900", "bold")]:
            if fonts is None or not (fonts / f'jetbrains_sans_{style}.ttf').is_file():
                continue
            faces += ('@font-face {font-family:"Nuvio JetBrains Sans";'
                      f'src:url("fonts/jetbrains_sans_{style}.ttf");font-weight:{weight};}}')
        css = (reference_dir / name).read_text().replace("/* __NUVIO_PLAYER_FONT_FACES__ */", faces)
        route.fulfill(content_type="text/css", body=css)
    elif name in BLOBS or name in ("party.js", "party.css", "loading-indicator.js"):
        route.fulfill(path=reference_dir / name)
    elif fonts is not None and name.startswith("jetbrains_sans_") and name.endswith(".ttf"):
        route.fulfill(path=fonts / name)
    else:
        route.abort()


def reference(page, width):
    page.set_viewport_size({"width": width, "height": width * 9 // 16})
    page.evaluate("""pip => {
        window.playerControls({
            title: "gpui-test.mkv", pipLabel: "Picture in picture", isInPip: pip,
            themeAccentColor: "#f5f5f5", themeOnAccentColor: "#0d0d0d",
            themeTimelineFillColor: "#f5f5f5", controlsVisible: true,
        });
        window.playerUpdate({position: 5, duration: 20, bufferedPosition: 5,
                             paused: true, loading: false, volumeLevel: 1});
        return document.fonts.ready;
    }""", width == 480)
    page.wait_for_timeout(350)
    points = page.evaluate("""selectors => Object.fromEntries(
        [...document.querySelectorAll(selectors)].filter(e => e.getBoundingClientRect().width)
            .map(e => {
                const {x, y, width, height} = e.getBoundingClientRect();
                return [e.id || e.dataset.command, [x, y, width, height].map(Math.round)];
            }))""", SELECTORS)
    page.screenshot(path=OUT / f"reference-{width}.png")
    return points


def center(image, name, box):
    """Find the painted foreground inside the reference control's search area."""
    x, y, w, h = box
    pad = 4 if name in ("timeLabel", "title") else 0
    pixels = image.load()
    foreground = [
        (u, v) for u in range(x - pad, x + w + pad) for v in range(y - pad, y + h + pad)
        if min(pixels[u, v][:3]) > 166
        # Ignore the white part of the track and measure only the thumb.
        and (name != "volumeSlider" or abs(v - y - h / 2) > 5)
    ]
    if not foreground:
        raise ValueError(f"{name} missing in {image.filename}")
    return [(min(axis) + max(axis)) / 2 for axis in zip(*foreground)]


def compare(page, width):
    boxes = reference(page, width)
    report = {}
    with Image.open(OUT / f"reference-{width}.png") as ref, Image.open(OUT / f"gpui-{width}.png") as app:
        anchors = []
        for name, (x, y, w, h) in boxes.items():
            pad = 4 if name in ("timeLabel", "title") else 0
            x0, y0 = max(0, x - pad), max(0, y - pad)
            x1, y1 = min(width, x + w + pad), min(ref.height, y + h + pad)
            anchor = {"id": name, "region": [x0, y0, x1 - x0, y1 - y0],
                      "target_rgb": [255, 255, 255], "color_tolerance": 88}
            if name == "volumeSlider":
                anchor["exclude_y"] = [math.ceil(y + h / 2 - 5), math.floor(y + h / 2 + 5)]
            anchors.append(anchor)
        manifest = {"screen": "player", "state": "paused at 5s, PiP" if width == 480 else "paused at 5s",
                    "viewport_px": [width, width * 9 // 16], "max_edge_error_px": 2, "pixel_threshold": 16,
                    "reference": f"reference-{width}.png", "gpui": f"gpui-{width}.png", "anchors": anchors}
        metrics, difference = measure_pair(ref, app, manifest)
        (OUT / f"points-manifest-{width}.json").write_text(json.dumps(manifest, indent=2) + "\n")
        (OUT / f"points-screen-{width}.json").write_text(json.dumps(metrics, indent=2) + "\n")
        difference.save(OUT / f"diff-4x-{width}.png")
        print(f"{width}px: 2px edge budget {'met' if metrics['geometry_within_budget'] else 'not met'}; "
              f"{metrics['changed_fraction']:.2%} of pixels differ by more than 16/255 in a channel")
        for name, box in boxes.items():
            a = center(ref, name, box)
            b = center(app, name, box)
            report[name] = {"reference": a, "gpui": b, "offset": [b[0] - a[0], b[1] - a[1]]}
    (OUT / f"points-{width}.json").write_text(json.dumps(report, indent=2) + "\n")
    largest = max(abs(n) for item in report.values() for n in item["offset"])
    print(f"{width}px: {len(report)} controls, maximum horizontal or vertical offset {largest}px")
    # At 640px the reference elides individual button labels in a shrinking flex row.
    historical_center_gate = largest <= (5 if width == 640 else 3)
    return historical_center_gate and (os.getenv("NUVIO_HUD_STRICT") != "1" or metrics["geometry_within_budget"])


def compare_error(page, width):
    """Match the error-before-first-frame state; neither side displays a prior video."""
    height = width * 9 // 16
    page.set_viewport_size({"width": width, "height": height})
    page.add_style_tag(content="html {background:black!important;}")
    page.evaluate("""() => {
        window.playerControls({title: "gpui-test.mkv", controlsVisible: false, isInPip: false,
            themeAccentColor:"#f5f5f5", themeOnAccentColor:"#0d0d0d", themeAccentStrongColor:"#ffffff",
            playbackErrorTitle:"Playback error", playbackErrorMessage:"Could not play this file or stream.",
            playbackErrorActionLabel:"Go back"});
        return document.fonts.ready;
    }""")
    page.locator("#playbackError.visible").wait_for()
    page.wait_for_timeout(350)
    ids = ("playbackErrorTitle", "playbackErrorMessage", "playbackErrorAction")
    anchors = []
    for name in ids:
        box = page.locator("#" + name).bounding_box()
        if box is None:
            raise ValueError(f"release error fixture missing {name}")
        x, y = math.floor(box["x"]) - 5, math.floor(box["y"]) - 5
        w, h = math.ceil(box["x"] + box["width"]) + 5 - x, math.ceil(box["y"] + box["height"]) + 5 - y
        target = 184 if name == "playbackErrorMessage" else 245 if name == "playbackErrorAction" else 255
        tol = 32 if name == "playbackErrorMessage" else 16 if name == "playbackErrorAction" else 68
        anchors.append({"id": name, "region": [x, y, w, h], "target_rgb": [target] * 3, "color_tolerance": tol})
    manifest = {"screen": "player-error", "state": "unplayable source, before first frame", "viewport_px": [width,height],
                "reference": f"reference-error-{width}.png", "gpui": f"gpui-error-{width}.png",
                "max_edge_error_px": 2, "pixel_threshold": 16, "anchors": anchors}
    page.screenshot(path=OUT / manifest["reference"])
    with Image.open(OUT / manifest["reference"]) as ref, Image.open(OUT / manifest["gpui"]) as actual:
        report, difference = measure_pair(ref, actual, manifest)
    (OUT / f"points-manifest-error-{width}.json").write_text(json.dumps(manifest, indent=2) + "\n")
    (OUT / f"points-screen-error-{width}.json").write_text(json.dumps(report, indent=2) + "\n")
    difference.save(OUT / f"diff-4x-error-{width}.png")
    print(f"{width}px error: {[(k,a.get('edge_delta')) for k,a in report['anchors'].items()]}; "
          f"{report['changed_fraction']:.2%} of pixels exceed threshold")
    passed = report["declared_checks_passed"]
    if width == 640 and (OUT / "gpui-error-hover-640.png").exists():
        # A separate state: hovering must use the active theme's strong accent.
        page.locator("#playbackErrorAction").hover()
        page.wait_for_timeout(250)
        hover = {**manifest, "state": "unplayable source, Go back hovered",
                 "reference": "reference-error-hover-640.png", "gpui": "gpui-error-hover-640.png",
                 "anchors": [{**a, "target_rgb": [255] * 3} if a["id"] == "playbackErrorAction" else a for a in anchors]}
        page.screenshot(path=OUT / hover["reference"])
        with Image.open(OUT / hover["reference"]) as ref, Image.open(OUT / hover["gpui"]) as actual:
            report, difference = measure_pair(ref, actual, hover)
            report["button_fill_rgb"] = {"reference": list(ref.convert("RGB").getpixel((215,228))),
                                         "gpui": list(actual.convert("RGB").getpixel((215,228)))}
        fill_ok = all(rgb == [255] * 3 for rgb in report["button_fill_rgb"].values())
        passed &= report["declared_checks_passed"] and fill_ok
        (OUT / "points-manifest-error-hover-640.json").write_text(json.dumps(hover, indent=2) + "\n")
        (OUT / "points-screen-error-hover-640.json").write_text(json.dumps(report, indent=2) + "\n")
        difference.save(OUT / "diff-4x-error-hover-640.png")
        print(f"640px Go back hover: strong-accent samples {report['button_fill_rgb']}; geometry={report['geometry_within_budget']}")
    return passed


WIDTHS = (1024, 1440, 768, 640, 480)


def write_report():
    samples = []
    for width in WIDTHS:
        sample = {"width": width, "points": json.loads((OUT / f"points-{width}.json").read_text())}
        for source in ("reference", "gpui"):
            png = (OUT / f"{source}-{width}.png").read_bytes()
            sample[source] = "data:image/png;base64," + base64.b64encode(png).decode("ascii")
        samples.append(sample)
    template = Path(__file__).with_name("hud-report.html").read_text()
    data = json.dumps(samples).replace("<", r"\u003c")
    (OUT / "compare.html").write_text(template.replace("/*SAMPLES*/[]", data))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--reference", type=Path, required=True, help="Local 0.1.44-beta overlay directory")
    parser.add_argument("--fonts", type=Path, help="Optional directory of JetBrains Sans TTFs")
    args = parser.parse_args()
    reference_dir = args.reference
    for name, expected in BLOBS.items():
        if not (reference_dir / name).is_file():
            parser.error(f"Missing reference file {reference_dir / name}")
        actual = subprocess.check_output(["git", "hash-object", reference_dir / name], text=True).strip()
        if actual != expected:
            raise SystemExit(f"{name} differs from 0.1.44-beta. Review the reference before comparing.")
    with sync_playwright() as playwright:
        # CI installs the matching Playwright browser, independent of system Chromium.
        executable = None if os.getenv("NUVIO_HUD_BROWSER") == "bundled" else shutil.which("chromium")
        executable = os.getenv("NUVIO_HUD_CHROMIUM") or executable
        browser = playwright.chromium.launch(executable_path=executable, chromium_sandbox=True)
        page = browser.new_page(reduced_motion="reduce")
        page.route("**/*", partial(serve, reference_dir=reference_dir, fonts=args.fonts))
        page.goto("http://hud.invalid/controls.html")
        page.add_style_tag(content="html {background: rgb(68,80,92) !important;}")
        results = [compare(page, width) for width in WIDTHS]
        error_widths = [w for w in (1024, 640) if (OUT / f"gpui-error-{w}.png").exists()]
        if error_widths:
            results.extend(compare_error(page, w) for w in error_widths)
        else:
            print("No offscreen failure fixtures: error screen was not checked by this capture run.")
        browser.close()
        write_report()
        if not all(results):
            raise SystemExit("Check the point offsets and captures in target/hud.")
