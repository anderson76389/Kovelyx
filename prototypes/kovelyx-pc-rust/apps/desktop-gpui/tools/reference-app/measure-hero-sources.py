#!/usr/bin/env python3
"""Measure genuine 0.1.44-beta inline Hero Catalogs selector and local readback."""
import argparse
import hashlib
import json
from pathlib import Path
from PIL import Image, ImageChops, ImageDraw

VIEW = {"wide": (1100, 860), "narrow": (1024, 576)}
PHASES = ("collapsed","capped","replaced","cleared","selected-home")
PINS = {
    'hero-sources-wide-collapsed.png': 'c33a660fbe3ef91276525576419ffc5fcea251c7a99ae86bd013e0139d649b0b',
    'hero-sources-wide-capped.png': '5f2816ac457998b613e24d0f57344073cb20fc53dc6a6c7e8c08665aa5f84ec4',
    'hero-sources-wide-replaced.png': '8f996c974781ce054e5cb2fa9918365e160ece56b0660e0aa76ed04ff5d2948c',
    'hero-sources-wide-cleared.png': 'ae68d6b00356d2fb174049852b7915c86d03ea760983250ebc84e358508c210e',
    'hero-sources-wide-selected-home.png': 'c22d8206ddf115f135dbe126fbc6b585231d24692a906685d9c47c1e4abc3ced',
    'hero-sources-narrow-collapsed.png': 'b5cead4dc1a3336975cf8e1eba70ab0a6c7387b7005d75650fdcf9cc5f2eecb6',
    'hero-sources-narrow-capped.png': '08fb545db143fd9a56d84a7af0e9bef02a327f253d1ecfb1ada578140cf777ff',
    'hero-sources-narrow-replaced.png': '8f8b82023d95c3c26c0bb27806e89cd0299e0ab7d0f69372204542b084bbe6e2',
    'hero-sources-narrow-cleared.png': 'f9466ac88538dbf41f0bed9922d7dc25b36e02177c22e9a26ac6a9f445f4d9ea',
    'hero-sources-narrow-selected-home.png': '8eb83f4d8807ed6faf8ba87fd6393e3e9806e81584fc3ef8840310b5299c26c3',
}

def pixels(im):
    stream = iter(im.tobytes())
    return zip(stream, stream, stream)

def bounds(im, roi, target):
    region = im.crop(roi)
    ink = Image.new("L", region.size)
    check = {
        "light": lambda p:min(p)>=132,
        "muted": lambda p:75<=min(p) and max(p)<195,
        "switch": lambda p:max(p)>=34,
        "shelf-ink": lambda p:min(p)>=155,
    }.get(target, lambda p:p==target)
    ink.putdata([255 if check(p) else 0 for p in pixels(region)])
    box = ink.getbbox()
    return [v+roi[i%2] for i,v in enumerate(box)] if box else None

def load(path, viewport):
    if path.is_symlink() or path.stat().st_nlink != 1:
        raise ValueError(f"{path}: linked screenshot is not independent raw evidence")
    with Image.open(path) as raw:
        if raw.format != "PNG" or raw.size != VIEW[viewport]:
            raise ValueError(f"{path}: wrong viewport")
        return raw.convert("RGB"), hashlib.sha256(path.read_bytes()).hexdigest()

def surface(im, viewport, phase, color):
    wide=viewport=="wide"
    collapsed=phase=="collapsed"
    roi=(378,631 if collapsed else 502,1068,716 if collapsed else 833) if wide else (
        78,481 if collapsed else 252,1012,567)
    x=768 if wide else 705
    positions=([679] if wide else [531]) if collapsed else (
        [553,620,701,782] if wide else [306,368,445,522])
    local=im.crop(roi)
    marker=(1,254,1)
    first=(x,positions[0])
    if im.getpixel(first)!=color: return None
    for y in positions:
        if im.getpixel((x,y))==color:
            ImageDraw.floodfill(local,(x-roi[0],y-roi[1]),marker)
    b=bounds(local,(0,0,*local.size),marker)
    return [v+roi[i%2] for i,v in enumerate(b)] if b else None

def areas(viewport,phase):
    wide=viewport=="wide"
    collapsed=phase=="collapsed"
    if phase=="selected-home":
        # Capture uses exactly the art-free Rust fixture, not a custom image.
        return {}  # hero identity is certified by repository readback, not OCR.
    bx=389 if wide else 85
    tx=403 if wide else 99
    wh=1024 if wide else 973
    top=((639 if collapsed else 511) if wide else (490 if collapsed else 261))
    out={
        "section-heading": ((bx+17,top-28,bx+165,top-9),"muted"),
        "summary-count": ((tx-3,top+9,tx+231,top+34),"light"),
        "summary-names": ((tx-3,top+32,tx+429,top+58),"muted"),
        "summary-chevron": ((wh,top+14,wh+24,top+37),"muted"),
    }
    if not collapsed:
        y=(620,701,782) if wide else (368,445,522)
        for k, point in enumerate(y,1):
            out[f"row-{k}-title"]=((tx-5,point-22,tx+310,point),"light")
            out[f"row-{k}-description"]=((tx-5,point+1,tx+328,point+23),"muted")
            center=(1014 if wide else 966)
            out[f"row-{k}-switch"]=((center-29,point-19,center+29,point+20),"switch")
    return out

def verify_readback(file):
    entries=file.read_text().splitlines()
    local=next(json.loads(s.split("=",1)[1]) for s in entries if s.startswith("localPayload="))
    items=local["items"]
    assert [r["key"] for r in items]==[f"fixture.hero:movie:{c}" for c in ("first","second","third")]
    assert [r["enabled"] for r in items]==[False,True,True]
    assert [r["heroSourceEnabled"] for r in items]==[False,True,True]
    for phase,keys in (("collapsed","[first, second]"),("capped","[first, second]"),
                       ("replaced","[second, third]"),("cleared","[]"),
                       ("before-reload","[second, third]"),("after-reload","[second, third]"),
                       ("selected-home","[second, third]")):
        actual=[e for e in entries if e.startswith(f"{phase} selected={keys} homeHero=")]
        assert len(actual)==1 and actual[0].endswith("visibleShelves=[Second catalog - Movies, Third catalog - Movies]")
        if phase=="cleared":
            assert "homeHero=[]" in actual[0]
    return local

def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("release",type=Path)
    parser.add_argument("--viewport",choices=VIEW)
    parser.add_argument("--phase",choices=PHASES)
    parser.add_argument("--native",type=Path,help="one fresh native PNG, requires --viewport and --phase")
    parser.add_argument("--native-surface",default="1a1a1a",help="exact candidate selector fill, default matches original")
    args=parser.parse_args()
    if args.native and (not args.viewport or not args.phase or args.phase=="selected-home"):
        parser.error("native comparison requires a single Settings selector phase and viewport (not selected-home)")
    report={}
    for vp in [args.viewport] if args.viewport else VIEW:
        persisted=verify_readback(args.release/f"hero-sources-{vp}-readback.txt")
        for phase in [args.phase] if args.phase else PHASES:
            name=f"hero-sources-{vp}-{phase}.png"
            image,sha=load(args.release/name,vp)
            if sha!=PINS[name]: raise ValueError(f"{name}: not the exact packaged screenshot")
            record={"viewport_px":VIEW[vp],"reference_sha256":sha}
            if phase=="selected-home":
                record["reloaded_settings"]=persisted
                record["hero_published_in_order"]=["Third fixture movie","Second fixture movie"]
                record["scope"]="Home capture + publisher readback, not native visual pairing"
                report[name]=record
                continue
            rois=areas(vp,phase)
            refs={k:bounds(image,roi,target) for k,(roi,target) in rois.items()}
            refs["selector-fill"]=surface(image,vp,phase,(26,26,26))
            if any(r is None for r in refs.values()):
                raise ValueError(f"{name}: missing original anchor {refs}")
            record["original_boxes"]=refs
            if args.native:
                native,native_hash=load(args.native,vp)
                if native_hash in PINS.values(): raise ValueError("An original cannot substitute for current native output")
                n={k:bounds(native,roi,target) for k,(roi,target) in rois.items()}
                n["selector-fill"]=surface(native,vp,phase,tuple(bytes.fromhex(args.native_surface)))
                right=refs["selector-fill"]
                r,g,b=ImageChops.difference(image.crop(right),native.crop(right)).split()
                hist=ImageChops.lighter(ImageChops.lighter(r,g),b).histogram()
                record.update(native_sha256=native_hash,native_boxes=n,
                    native_minus_original_px={k:[new-old for new,old in zip(n[k],r)] if n[k] else None for k,r in refs.items()},
                    rgb_region=right, max_rgb_channel_threshold=16, scoped_rgb_changed_fraction=sum(hist[17:])/sum(hist))
            report[name]=record
    print(json.dumps(report,indent=2))

if __name__=="__main__":
    main()
