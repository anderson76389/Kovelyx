"""Measure unchanged reference versus native Person screenshots on one fixed, synthetic fixture.
Neither image is resized, translated, thresholded *before* pixel comparison, or emitted.
The reported boxes measure solid interiors, not claimed layout bounds. Requires PIL, numpy and scipy.
"""
import argparse, hashlib, json
from pathlib import Path
import numpy as np
from PIL import Image
from scipy.ndimage import binary_opening, label, find_objects
REF = {1060:"d5a9c1f44a51954884476400c5965b742eb47b7ba3d4373c16ede52b3c60db70",
       760:"42c82521d5814c35a7504136e50811ad7eb08acd1e91baf84d04ad6fd876f547"}
def digest(p):
    with p.open('rb') as f: return hashlib.file_digest(f,'sha256').hexdigest()
def load(path,w):
    if path.is_symlink() or path.stat().st_size>8*1024*1024: raise ValueError("unexpected frame")
    with Image.open(path) as im:
        if im.format!='PNG' or im.size!=(w,760): raise ValueError("unexpected format or dimensions")
        return np.asarray(im.convert("RGB"),dtype=np.uint8)
def regions(a, color):
    # A thin horizontal gradient can have exactly the selected gray. Remove only
    # such narrow strips for box measurements; pixel metrics use the unchanged RGBs.
    mask=binary_opening(np.all(a==color,axis=2),structure=np.ones((15,5),dtype=bool))
    objects,_=label(mask)
    out=[]
    for y,x in find_objects(objects):
        w=x.stop-x.start; h=y.stop-y.start
        if 64<w<340 and h>80:
            out.append((x.start,y.start,w,h))
    return sorted(out,key=lambda p:(p[1],p[0]))
def measure(a,w):
    colors={n:regions(a,n) for n in (26,34)}
    avatar=[p for p in colors[34] if (p[0]<230 if w==1060 else 260<p[0]<380) and p[1]<180 and .9<=p[2]/p[3]<=1.1]
    result={"avatar":list(avatar[0]) if len(avatar)==1 else None}
    # Original placeholder gray is #1a. Record #22 as a mismatch rather than
    # silently treating a wrong-colored but geometrically similar card as passing.
    for row in (0,1) if w==1060 else (0,):
        name='popular' if row==0 else 'latest'
        options=[]
        for c,boxes in colors.items():
            cards=[p for p in boxes if (p[0]>=395 if w==1060 else p[1]>=360) and p[3]>p[2]]
            ys=sorted({p[1] for p in cards})
            if len(ys)>row:
                rr=[p for p in cards if p[1]==ys[row]]
                if rr: options.append((c,rr))
        if len(options)==1:
            color,items=options[0];result[name]={'gray':color,'art':[list(p) for p in items]}
        else:result[name]=None
    return result
def compare(ref,native,w):
    r,n=load(ref,w),load(native,w)
    if digest(ref)!=REF[w]:raise ValueError("reference mismatch: independently reproduce the pinned fixture")
    a,b=measure(r,w),measure(n,w); diffs=[];bad=[]
    def box(key,p,q):
        if p is None or q is None:bad.append(key+":missing");return
        for suff,x,y in zip(("x","y","width","height"),p,q):
            diffs.append({"anchor":key+"."+suff,"reference":x,"native":y,"delta":y-x})
    box("avatar",a["avatar"],b["avatar"])
    for key in ("popular","latest") if w==1060 else ("popular",):
        if not a[key] or not b[key] or len(a[key]["art"])!=len(b[key]["art"]):bad.append(key+":number-of-cards");continue
        if a[key]["gray"]!=b[key]["gray"]:bad.append(key+":placeholder-color")
        for i,(p,q) in enumerate(zip(a[key]["art"],b[key]["art"])):
            box(key+"."+str(i),p,q)
    maximum=np.max(np.abs(r.astype(np.int16)-n.astype(np.int16)),axis=2)
    return {"viewport":[w,760],"reference_sha256":digest(ref),"native_sha256":digest(native),
            "reference":a,"native":b,"anchors":diffs,"within_2px":sum(abs(d["delta"])<=2 for d in diffs),
            "measured_geometry_edges":len(diffs),"geometry_and_color_pass":not bad and all(abs(d["delta"])<=2 for d in diffs),
            "missing_or_color_mismatch":bad,"pixel_fraction_channel_delta_gt16":round(float(np.mean(maximum>16)),6),
            "exact_rgb_pixel_fraction":round(float(np.mean(maximum==0)),6)}
def main():
    p=argparse.ArgumentParser(description=__doc__)
    for name in ("reference-wide","native-wide","reference-compact","native-compact"):p.add_argument("--"+name,type=Path,required=True)
    opt=p.parse_args();rows=[compare(opt.reference_wide,opt.native_wide,1060),compare(opt.reference_compact,opt.native_compact,760)]
    print(json.dumps({"scope":"Two same-state, same-size offscreen Linux component renders. Exact RGB comparison; geometric gate measures only colored art interiors, not type, interactions or full-app parity.","cases":rows},indent=2,sort_keys=True))
    return 0 if all(r["geometry_and_color_pass"] for r in rows) else 1
if __name__=="__main__": raise SystemExit(main())
