#!/usr/bin/env python3
"""Measure startup wordmark and loading arc on untouched released and native captures."""
import argparse
import hashlib
import json
from pathlib import Path
from PIL import Image, ImageChops

PHASES=("startup-wait-128ms","startup-wait-832ms","startup-wait","startup-wait-narrow")


def box(im, roi):
    cut=im.crop(roi)
    data=iter(cut.tobytes())
    mask=Image.new("L",cut.size)
    mask.putdata([255 if min(v)>=38 else 0 for v in zip(data,data,data)])
    box=mask.getbbox()
    return [v+roi[i%2] for i,v in enumerate(box)] if box else None


def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("release",type=Path)
    parser.add_argument("native",type=Path,nargs="?")
    args=parser.parse_args()
    report={}
    for phase in PHASES:
        files=[args.release/f"{phase}.png"]
        if args.native:
            files.append(args.native/f"native-{phase}.png")
        assets=[Image.open(p).convert("RGB") for p in files]
        ref=assets[0]; w,h=ref.size; assert (w,h)==(720 if phase.endswith("narrow") else 1024,576)
        anchors={"wordmark":(w//2-100,245,w//2+101,324),"rotating-arc":(w//2-27,328,w//2+27,390)}
        record=report[phase]={"viewport":[w,h],"background_rgb":ref.getpixel((10,10)),
                              "reference_sha256":hashlib.sha256(files[0].read_bytes()).hexdigest(),
                              "boxes":{}}
        for label,roi in anchors.items():
            first=box(ref,roi)
            item=record["boxes"][label]={"reference":first}
            if args.native:
                other=assets[1];assert other.size==ref.size
                second=box(other,roi)
                item.update(native=second,gpui_minus_reference_px=[b-a for a,b in zip(first,second)]
                                                               if first and second else None)
        if args.native:
            area=(w//2-110,245,w//2+110,390)
            r,g,b=ImageChops.difference(ref.crop(area),assets[1].crop(area)).split()
            hist=ImageChops.lighter(r,ImageChops.lighter(g,b)).histogram()
            record.update(native_sha256=hashlib.sha256(files[1].read_bytes()).hexdigest(),
                          scoped_rgb_gt16_fraction=sum(hist[17:])/sum(hist),comparison_region=area)
    print(json.dumps(report,indent=2))


if __name__=="__main__":
    main()
