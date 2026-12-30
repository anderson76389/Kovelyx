#!/usr/bin/env python3
"""Check exact packaged episode/season Watched reference states and strict ±2 px native geometry."""
import argparse
import hashlib
import json
from pathlib import Path
from PIL import Image, ImageChops, ImageDraw

VIEW = (1150, 1000)
FILL = (26, 26, 26)
GRIP = (58, 64, 64)
DIVIDER = (29, 31, 31)
TILE = (59, 59, 59)
PANEL_ROI = (235, 640, 915, 998)
CUT = (275, 980)
STATE = {
    "default": ("Second", "S1 E2 • Season 1", ("Mark as watched", "Mark previous as watched", "Mark Season 1 as watched")),
    "previous-marked": ("Second", "S1 E2 • Season 1", ("Mark as watched", "Mark previous as unwatched", "Mark Season 1 as watched")),
    "all-marked": ("Second", "S1 E2 • Season 1", ("Mark as unwatched", "Mark previous as unwatched", "Mark Season 1 as unwatched")),
    "first": ("First", "S1 E1 • Season 1", ("Mark as watched", "Mark Season 1 as watched")),
    "season-two": ("Season 2", None, ("Mark Season 2 as watched", "Mark previous seasons as watched")),
    "season-previous-seasons-marked": ("Season 2", None, ("Mark Season 2 as watched",)),
    "season-first-season": ("Season 1", None, ("Mark Season 1 as watched",)),
}
PINS = {
    'default': '403baeafa1292539ab77220d4fad345d62f27c60568c2cffc990d7d0a8adae2a',
    'previous-marked': '761c50eea0b6739161eec6ac66b1eac50d16e3c3d2f5d2346ff2497895972a56',
    'all-marked': '33ed90b6e1f8b68dc8eba0625aa3e5940ce60c8ba552d59ddca3940f6430cb02',
    'first': '3bbc3e3604d346789318098e8cfb36e9b5df5a4b8f2d4db44fc8754abd93d4f7',
    'season-two': '31913b679e4cef753b9daf9766c8f8e56a1f9428e6b481c0adddb113541ccb92',
    'season-previous-seasons-marked': '76d217f155eab451cbf753f5d8304fcee9babb5f71934a36cded21caf502216c',
    'season-first-season': 'd2546924387fbd8f061124e1c012a3f1d2377ee148e37df527d0eefc3a08c414',
}


def png(path):
    if path.is_symlink() or path.stat().st_nlink != 1:
        raise ValueError(f"{path}: linked screenshot is not independent raw evidence")
    with Image.open(path) as raw:
        if raw.format != "PNG" or raw.size != VIEW:
            raise ValueError(f"{path}: expected a raw {VIEW[0]}×{VIEW[1]} PNG")
        result = raw.convert("RGB")
    return result, hashlib.sha256(path.read_bytes()).hexdigest()


def pixels(image):
    raw = iter(image.tobytes())
    return zip(raw, raw, raw)


def bounds(im, roi, criterion):
    x, y = roi[:2]
    region = im.crop(roi)
    mask = Image.new("L", region.size)
    check = {
        "light": lambda p: min(p) >= 205,
        "muted": lambda p: min(p) >= 114 and max(p) <= 187,
    }.get(criterion, lambda p: p == criterion)
    mask.putdata([255 if check(p) else 0 for p in pixels(region)])
    box = mask.getbbox()
    return None if box is None else [x + box[0], y + box[1], x + box[2], y + box[3]]


def panel(im):
    x0, y0, _, _ = PANEL_ROI
    region = im.crop(PANEL_ROI)
    hit = (1, 254, 1)
    point = (575, 976)
    if im.getpixel(point) != FILL:
        return None
    ImageDraw.floodfill(region, (point[0] - x0, point[1] - y0), hit)
    box = bounds(region, (0, 0, *region.size), hit)
    return [v + (x0, y0)[i % 2] for i, v in enumerate(box)] if box else None


def row_runs(im):
    # Four columns across each tile are enough; exact tile grey excludes the
    # scrim, sheet border, and controller focus ring.
    flags = []
    for y in range(650, 989):
        if any(im.getpixel((x, y)) == TILE for x in (284, 288, 290, 309, 312, 314)):
            flags.append(y)
    runs = []
    for y in flags:
        if runs and y == runs[-1][-1]:
            runs[-1][-1] += 1
        else:
            runs.append([y, y+1])
    return [r for r in runs if r[1] - r[0] >= 22]


def layout(original, state):
    title, subtitle, actions = STATE[state]
    pane = panel(original)
    if pane is None:
        raise ValueError(f"{state}: original panel absent")
    y = pane[1]
    rows = row_runs(original)
    if len(rows) != len(actions):
        raise ValueError(f"{state}: expected {len(actions)} packaged rows, found {len(rows)}")
    head_delim = rows[0][0]
    anchors = {
        "grip": ((540, y+2,610,y+22), GRIP),
        "header-title": ((273,y+23,405,y+58), "light"),
        "header-divider": ((274,head_delim-19,875,head_delim-3), DIVIDER),
    }
    if subtitle:
        anchors["header-subtitle"] = ((273,y+52,442,y+83),"muted")
    for index,(top,bottom) in enumerate(rows,1):
        cy = (top+bottom)//2
        anchors[f"action-{index}-tile"] = ((275,cy-24,322,cy+24),TILE)
        anchors[f"action-{index}-icon"] = ((286,cy-12,313,cy+12),"light")
        anchors[f"action-{index}-label"] = ((327,cy-14,703,cy+14),"light")
    return anchors,rows


def compare(original, native, state):
    title, subtitle, actions = STATE[state]
    anchors, rows = layout(original,state)
    rb={k:bounds(original,roi,fill) for k,(roi,fill) in anchors.items()}
    rb["panel-fill"]=panel(original)
    if any(v is None for v in rb.values()):
        raise ValueError(f"{state}: shipped anchor missing (check raw state)")
    result={"viewport":VIEW,"expected_header":[title]+([subtitle] if subtitle else []),
            "expected_actions":actions,"exact_reference_boxes":rb,"reference_tile_runs":rows}
    if native is None:
        return result
    nb={k:bounds(native,roi,fill) for k,(roi,fill) in anchors.items()}
    nb["panel-fill"]=panel(native)
    seen=row_runs(native)
    faults=[]
    if len(seen)!=len(actions):
        faults.append(f"action row count: expected {len(actions)}, found {len(seen)}")
    delta={}
    for key,before in rb.items():
        after=nb[key]
        if after is None:
            delta[key]=None
            faults.append(f"{key}: missing or unreadable native anchor")
        else:
            changes=[b-a for a,b in zip(before,after)]
            delta[key]=changes
            if max(map(abs,changes))>2:
                faults.append(f"{key}: {changes} outside ±2 px")
    roi=rb["panel-fill"]
    r,g,b=ImageChops.difference(original.crop(roi),native.crop(roi)).split()
    hist=ImageChops.lighter(ImageChops.lighter(r,g),b).histogram()
    result.update(native_boxes=nb,native_minus_release_edges_px=delta,native_tile_runs=seen,
                  rgb_comparison_roi=roi,max_rgb_channel_threshold=16,rgb_changed_fraction=sum(hist[17:])/sum(hist),
                  failures=faults)
    return result


def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("reference",type=Path)
    parser.add_argument("native",type=Path,nargs="?")
    parser.add_argument("--state",choices=STATE)
    args=parser.parse_args()
    states=(args.state,) if args.state else STATE
    result={}
    originals=set(PINS.values())
    native_hashes=set()
    for state in states:
        ref,ref_sha=png(args.reference/f"episode-watched-{state}.png")
        if ref_sha!=PINS[state]:
            raise ValueError(f"{state}: not the exact pinned packaged reference frame")
        nat=None
        if args.native:
            if args.native.is_file() and args.state:
                path=args.native
            else:
                path=args.native/f"native-episode-watched-{state}.png"
                if state=="default" and not path.exists():
                    path=args.native/"episode-group-actions-native.png"
            nat,nat_sha=png(path)
            if nat_sha in originals or nat_sha in native_hashes:
                raise ValueError(f"{state}: substituted or repeated screenshot")
            native_hashes.add(nat_sha)
        result[state]=compare(ref,nat,state)
        result[state]["release_sha256"]=ref_sha
        if nat:
            result[state]["native_sha256"]=nat_sha
    print(json.dumps(result,indent=2))
    if args.native and any(v["failures"] for v in result.values()):
        raise SystemExit(1)


if __name__=="__main__":
    main()
