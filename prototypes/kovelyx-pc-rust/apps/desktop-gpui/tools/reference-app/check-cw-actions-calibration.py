#!/usr/bin/env python3
"""Strict 1024×576 CW geometry for pinned settled zoom and unanchored sheet."""
import argparse
import hashlib
import importlib.util
import json
from pathlib import Path
from PIL import Image, ImageChops

spec = importlib.util.spec_from_file_location("cw_base", Path(__file__).with_name("compare-cw-actions.py"))
base = importlib.util.module_from_spec(spec)
spec.loader.exec_module(base)

PINS = {
    "sheet":("release-cw-actions-s2e1.png","f3b0c82caab1942bd6d5f0a5c45a1bfd280ef8c364207a40e5a3138e82fd7a37"),
    "zoom":("release-cw-actions-s2e1-zoom.png","f45f446d94d949fa5097cb721e8adc29047e089ee8cba323821957d3ee58ecb0"),
}
NATIVE = {
    "sheet":"cw-actions-s2e1-native-unanchored.png",
    "zoom":"cw-actions-s2e1-native-press-settled.png",
    "onset":"cw-actions-s2e1-native-press-onset.png",
}
S_PEERS = {
    "grip": ((475,135,548,153),(58,64,64)),
    "poster": base.SHEET["poster"],
    "header-divider": base.SHEET["header-divider"],
}
for label,y in zip(base.LABELS,(298,354,410,466,522)):
    S_PEERS[f"{label}-icon-tile"] = base.SHEET[f"{label}-icon-tile"]
    # Focus outlines belong to the keyboard state and must not pollute icon ink.
    S_PEERS[f"{label}-icon"] = ((225,y-12,248,y+12),"white")
Z_PEERS = {
    "poster": base.ZOOM["poster"],
    "progress-pill": ((431,223,594,246),(26,26,26)),
    "progress-fill": ((438,229,486,241),(245,245,245)),
}
for label in base.LABELS[:4]:
    Z_PEERS[f"{label}-icon"] = base.ZOOM[f"{label}-icon"]
    Z_PEERS[f"{label}-lower-divider"] = base.ZOOM[f"{label}-lower-divider"]


def read_png(path):
    if path.is_symlink() or path.stat().st_nlink != 1:
        raise ValueError(f"{path}: not an independent regular screenshot")
    with Image.open(path) as raw:
        if raw.format != "PNG" or raw.size != (1024,576):
            raise ValueError(f"{path}: expected raw 1024×576 PNG")
        image=raw.convert("RGB")
    return image,hashlib.sha256(path.read_bytes()).hexdigest()


def measure(image,phase):
    rois = S_PEERS if phase == "sheet" else Z_PEERS
    return {**{k:base.bounds(image, box, fill) for k,(box,fill) in rois.items()},
            "panel-fill":base.panel(image,phase,(26,26,26))}


def edge_check(before, after):
    return [b-a for a,b in zip(before,after)] if before is not None and after is not None else None


def analyze(original,native,phase):
    release=measure(original,phase)
    current=measure(native,phase)
    if any(v is None for v in release.values()):
        raise ValueError("one or more pinned original geometry anchors did not paint")
    delta={k:edge_check(r,current[k]) for k,r in release.items()}
    violations=[]
    for name,e in delta.items():
        if e is None:
            violations.append(f"{name}: missing or unreadable native anchor")
        elif max(map(abs,e))>2:
            violations.append(f"{name}: edge delta {e} exceeds ±2 px")
    diagnostics=base.SHEET if phase=="sheet" else base.ZOOM
    diagnostic_edges={}
    for name,(roi,target) in diagnostics.items():
        if name in release: continue
        r=base.bounds(original,roi,target)
        n=base.bounds(native,roi,target)
        diagnostic_edges[name]={"reference":r,"native":n,"delta":edge_check(r,n)}
    if phase == "zoom":
        # Exact deterministic original-card interior. Intentional backdrop/blur
        # differences are not scored; the same poster copy must not remain there.
        origin_pixels=native.crop((103,80,252,238)).getdata()
        ghost_fraction=sum((b>=58 and g>=43 and b>=r+22) for r,g,b in origin_pixels)/(149*158)
        if ghost_fraction>0.02:
            violations.append(f"settled source-cover duplicate occupies {ghost_fraction:.3%} of the original slot")
    else:
        ghost_fraction=None
    roi=(202,131,822,566) if phase=="sheet" else (372,327,652,576)
    r,g,b=ImageChops.difference(original.crop(roi),native.crop(roi)).split()
    hist=ImageChops.lighter(ImageChops.lighter(r,g),b).histogram()
    return {"reference":release,"native":current,"edge_delta_px":delta,
            "diagnostic_nonbudgeted_ink":diagnostic_edges,"violations":violations,
            "settled_origin_poster_like_fraction":ghost_fraction,
            "roi":roi,"channel_threshold":16,"scoped_rgb_fraction":sum(hist[17:])/sum(hist)}


def native_onset(image):
    # This scene is native-only: the measured release inputs are settled stills.
    origin=base.bounds(image,(75,47,280,325),base.BLUE)
    expected=[92,60,268,321]
    violations=[]
    delta=edge_check(expected,origin)
    if delta is None or max(map(abs,delta))>2:
        violations.append(f"native onset poster origin {origin} differs from {expected}")
    if base.bounds(image,(480,80,543,145),base.BLUE) is not None:
        violations.append("native onset already shows the centered settled poster")
    return {"origin_bounds":origin,"expected_native_origin":expected,"edge_delta_px":delta,"violations":violations}


def main():
    cli=argparse.ArgumentParser(description=__doc__)
    cli.add_argument("reference",type=Path)
    cli.add_argument("native",type=Path)
    args=cli.parse_args()
    outputs={}
    native_hashes=set()
    for phase,(filename,digest) in PINS.items():
        original,original_hash=read_png(args.reference/filename)
        if original_hash!=digest:
            raise ValueError(f"{filename}: not the exact pinned original")
        new,new_hash=read_png(args.native/NATIVE[phase])
        if new_hash in {h for _,h in PINS.values()} or new_hash in native_hashes:
            raise ValueError(f"{phase}: substituted screenshot")
        native_hashes.add(new_hash)
        outputs[phase]=analyze(original,new,phase)
        outputs[phase].update(reference_sha256=original_hash,native_sha256=new_hash)
    new,new_hash=read_png(args.native/NATIVE["onset"])
    if new_hash in {h for _,h in PINS.values()} or new_hash in native_hashes:
        raise ValueError("onset: substituted screenshot")
    outputs["onset"]=native_onset(new)
    outputs["onset"]["native_sha256"]=new_hash
    print(json.dumps(outputs,indent=2))
    if any(o["violations"] for o in outputs.values()):
        raise SystemExit(1)


if __name__=="__main__":
    main()
