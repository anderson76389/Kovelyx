#!/usr/bin/env python3
"""Fixed synthetic Auth labels and click positions, never print arbitrary OCR."""
import argparse
import csv
import json
from collections import defaultdict
from pathlib import Path

FIXED=('welcome back','email','password','sign in')
OPTIONAL_MISSING={'initial':set(),'email-entered':{'email'},'password-entered':{'email','password'}}


def union(line,width,height):
    boxes=[]
    for r in line:
        x,y,w,h=(int(r[k]) for k in ('left','top','width','height'))
        if float(r['conf'])<45 or min(x,y)<0 or min(w,h)<=0 or x+w>width or y+h>height:
            raise ValueError('bad fixed-label geometry or confidence')
        boxes.append((x,y,x+w,y+h))
    return (min(b[0] for b in boxes),min(b[1] for b in boxes),max(b[2] for b in boxes),max(b[3] for b in boxes))


def labels(rows,width,height,stage,baseline=None):
    lines=defaultdict(list)
    for r in rows:
        if r['level']=='5' and r['text'].strip():
            lines[tuple(r[k] for k in ('page_num','block_num','par_num','line_num'))].append(r)
    found={k:[] for k in FIXED}; suffix=[]; caret=set()
    for line in lines.values():
        # The icon in front of a field is read as a sign of its own.
        while len(line)>1 and not any(c.isalnum() for c in line[0]['text']): line.pop(0)
        # Never discard low-confidence words before matching entire lines: a weak
        # 'with Link' must not transform that other control into exact 'Sign In'.
        text=' '.join(r['text'].strip('….,:').casefold() for r in line)
        # The caret of an empty field stands right before its label.
        if text[:1] in ('[','|') and text[1:] in ('email','password'):
            text=text[1:]; caret.add(text)
        if text in FIXED:
            found[text].append(union(line,width,height))
        elif text=='with link':
            suffix.append(union(line,width,height))
    counts={k:len(v) for k,v in found.items()}
    if any(n>1 or (n==0 and k not in OPTIONAL_MISSING[stage]) for k,n in counts.items()):
        raise ValueError('missing or duplicate fixed label')
    boxes={k:v[0] for k,v in found.items() if v}
    if baseline is not None:
        # A visible fixed anchor must be at its initial position, or fail closed.
        for k,b in boxes.items():
            # The caret is a little taller than the label, and part of its box.
            if any(abs(x-y)>(8 if k in caret and i%2 else 3) for i,(x,y) in enumerate(zip(b,baseline[k]))):
                raise ValueError('fixed anchor moved')
    else:
        if stage!='initial': raise ValueError('missing baseline')
        if any(boxes[a][3]>=boxes[b][1] for a,b in zip(FIXED,FIXED[1:])):
            raise ValueError('incorrect fixed-label vertical order')
    sign=boxes['sign in']; lineheight=sign[3]-sign[1]
    for l,t,r,b in suffix:
        if t<sign[3]+2*lineheight and b>sign[1]-lineheight and l<sign[2]+4*lineheight and r>sign[0]-4*lineheight:
            raise ValueError('possible split link action')
    return boxes


def coordinate(box,offset,width,height):
    x=(box[0]+box[2])//2+offset; y=(box[1]+box[3])//2
    if not offset<=x<width or not 0<=y<height:
        raise ValueError('target outside right client pane')
    return x,y


def main():
    p=argparse.ArgumentParser();p.add_argument('ocr',type=Path);p.add_argument('offset',type=int);p.add_argument('width',type=int);p.add_argument('height',type=int);p.add_argument('stage',choices=OPTIONAL_MISSING);p.add_argument('baseline',type=Path);p.add_argument('--target',choices=('email','sign in'))
    a=p.parse_args()
    try:
        if a.offset!=a.width//2 or not (1200<=a.width<=1600 and 750<=a.height<=1000): raise ValueError('bad client bounds')
        with a.ocr.open() as f: rows=list(csv.DictReader(f,delimiter='\t'))
        old=None
        if a.stage!='initial':
            state=json.loads(a.baseline.read_text()); old=state['boxes']
            if state['size']!=[a.offset,a.width,a.height] or set(old)!=set(FIXED): raise ValueError('client dimensions changed')
        boxes=labels(rows,a.width-a.offset,a.height,a.stage,old)
        if a.stage=='initial':
            a.baseline.write_text(json.dumps({'size':[a.offset,a.width,a.height],'boxes':boxes})+'\n')
        if a.target:
            if not ((a.stage=='initial' and a.target=='email') or (a.stage=='password-entered' and a.target=='sign in')): raise ValueError('out-of-order target')
            print(*coordinate(boxes[a.target],a.offset,a.width,a.height))
    except (OSError,ValueError,TypeError,KeyError,OverflowError,IndexError):
        # No raw input, body, text, coordinates or exception detail in diagnostics.
        raise SystemExit(1)

if __name__=='__main__': main()
