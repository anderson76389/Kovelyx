#!/usr/bin/env python3
"""Classify the two fixture-only patterns inside one client image; never dump pixels."""
import sys
from PIL import Image


def phase(image):
    rgb = image.convert('RGB')
    w, h = rgb.size
    if w < 32 or h < 32:
        return None

    def color(x):
        samples = [rgb.getpixel((int(w*x), int(h*y))) for y in (.40,.45,.50,.55,.60)]
        red = sum(r > 170 and g < 85 and b < 85 for r,g,b in samples)
        blue = sum(b > 170 and r < 85 and g < 85 for r,g,b in samples)
        if red >= 4:
            return 'R'
        if blue >= 4:
            return 'B'
        return '?'

    code = color(1/3) + color(2/3)
    return code if code in ('RB', 'BR') else None


def selftest():
    for w,h in ((640,360),(480,270),(1600,980)):
        im=Image.new('RGB',(w,h),(255,0,0)); im.paste((0,0,255),(w//2,0,w,h))
        assert phase(im)=='RB'
        im.paste((0,0,255),(0,0,w//2,h)); im.paste((255,0,0),(w//2,0,w,h))
        assert phase(im)=='BR'
        im.paste((0,0,0),(0,0,w,h)); assert phase(im) is None
    assert phase(Image.new('RGB',(10,10),(255,0,0))) is None
    print('10/10 synthetic fixture classifier cases passed.')

if __name__=='__main__':
    if sys.argv[1:] == ['--selftest']:
        selftest()
    else:
        with Image.open(sys.argv[1]) as frame:
            value=phase(frame)
        if value is None: sys.exit(1)
        print(value)
