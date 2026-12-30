"""Measure stable named text bounds separately. Tesseract coordinates are OCR observations,
not layout rectangles; publish missing labels and do not infer equality from unreadable text.
"""
import argparse,csv,hashlib,io,json,re,subprocess
from pathlib import Path
from compare_person import REF
def sha(p):
    with p.open('rb') as f:return hashlib.file_digest(f,'sha256').hexdigest()
def measure(p,w):
    out=subprocess.run(['tesseract',str(p),'stdout','--psm','11','tsv'],capture_output=True,check=True,text=True,timeout=30)
    words=[]
    for row in csv.DictReader(io.StringIO(out.stdout),delimiter='\t'):
        if row.get('level')=='5':
            words.append((str(row['text']).casefold(),*(int(row[k]) for k in ('left','top','width','height'))))
    # Broad, fixed, non-overlapping semantic bands. Never warp or align screenshots.
    targets=[('title-first','ada',(0,260,w//2,339)),('title-last','example',(0,260,w//2,339)),
             ('popular','popular',(w//3,0,w,85)),('latest','latest',(w//3,375,w,454)),
             ('born','born',(0,338,w//3,373)),('place','place',(0,391,w//3,424)),
             ('place-value','delft',(0,418,w//3,453)),('biography','biography',(0,515,w//3,568))] if w==1060 else [
             ('title-first','ada',(0,181,w,241)),('title-last','example',(0,181,w,241)),
             ('popular','popular',(0,349,w,412)),('latest','latest',(0,714,w,759)),
             ('born','born',(0,235,w,269)),('place-value','delft',(0,263,w,290)),('department','acting',(0,286,w,314))]
    result={}
    for key,word,(x1,y1,x2,y2) in targets:
        obs=[list(z[1:]) for z in words if z[0]==word and x1<=z[1]<x2 and y1<=z[2]<y2]
        result[key]=obs[0] if len(obs)==1 else None
    return result
def main():
    p=argparse.ArgumentParser(description=__doc__)
    for n in ('reference-wide','native-wide','reference-compact','native-compact'):p.add_argument('--'+n,type=Path,required=True)
    opt=p.parse_args();rows=[]
    for w,a,b in [(1060,opt.reference_wide,opt.native_wide),(760,opt.reference_compact,opt.native_compact)]:
        if sha(a)!=REF[w]:raise ValueError("Original fixture not reproduced")
        x,y=measure(a,w),measure(b,w);ed=[];missing=[]
        for k,r in x.items():
            n=y[k]
            if not r or not n:missing.append(k);continue
            for name,lv,rv in zip(('x','y','width','height'),r,n):
                ed.append({'label':k,'edge':name,'reference':lv,'native':rv,'delta':rv-lv})
        rows.append({'viewport':[w,760],'reference_sha256':sha(a),'native_sha256':sha(b),'missing':missing,'edges':ed,'within_2px':sum(abs(v['delta'])<=2 for v in ed),'measured':len(ed)})
    print(json.dumps({'scope':'Fixed synthetic labels only; OCR is not layout bounds or complete typography parity. A missing or unmatched label cannot pass.','cases':rows},sort_keys=True,indent=2))
    return 0 if all(not r['missing'] and r['within_2px']==r['measured'] for r in rows) else 1
if __name__=='__main__':raise SystemExit(main())
