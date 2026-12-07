#!/usr/bin/env python3
"""Scalar Python implementation of the numeric and software graphics kernels."""
from array import array
import json
import math
import sys
import time


def run(mode, n, a, b, c, pixels):
    if mode == 0:
        for i in range(n):
            ii = i*n
            for k in range(n):
                value = a[ii+k]
                kk = k*n
                for j in range(n):
                    c[ii+j] += value * b[kk+j]
    elif mode == 1:
        j = 0
        for i in range(1, n):
            bit = n//2
            while j >= bit:
                j -= bit
                bit //= 2
            j += bit
            if i < j:
                a[i], a[j] = a[j], a[i]
                b[i], b[j] = b[j], b[i]
        stage = 0
        length = 2
        while length <= n:
            wr0, wi0 = c[stage*2], c[stage*2+1]
            half = length//2
            for start in range(0, n, length):
                wr, wi = 1.0, 0.0
                for k in range(half):
                    left = start+k
                    right = left+half
                    tr = wr*a[right] - wi*b[right]
                    ti = wr*b[right] + wi*a[right]
                    ur, ui = a[left], b[left]
                    a[left], b[left], a[right], b[right] = ur+tr, ui+ti, ur-tr, ui-ti
                    wr, wi = wr*wr0 - wi*wi0, wr*wi0 + wi*wr0
            length *= 2
            stage += 1
    elif mode == 2:
        for y in range(n):
            dy = ((2*y+1)/n - 1.0) + 0.07
            for x in range(n):
                dx = ((2*x+1)/n - 1.0) - 0.12
                disc = 1.0 - dx*dx - dy*dy
                p = (y*n+x)*4
                if disc > 0.0:
                    z = math.sqrt(disc)
                    light = 0.3*dx - 0.4*dy + 0.8*z
                    if light < 0.0:
                        light = 0.0
                    shade = 0.2 + 0.8*light
                    pixels[p], pixels[p+1], pixels[p+2] = int(220.0*shade), int(140.0*shade), int(80.0*shade)
                else:
                    pixels[p], pixels[p+1], pixels[p+2] = 12, 18, 30
                pixels[p+3] = 255
    else:
        for p in range(n*n):
            pixels[p*4:p*4+4] = b'\x0c\x12\x1e\xff'
        for t in range(16):
            ax, ay = (t*113+31)%n, (t*71+17)%n
            bx, by = (t*53+n//2)%n, (t*137+n//3)%n
            cx, cy = (t*97+n//4)%n, (t*179+n//2)%n
            for y in range(min(ay,by,cy), max(ay,by,cy)+1):
                for x in range(min(ax,bx,cx), max(ax,bx,cx)+1):
                    e0 = (x-ax)*(by-ay) - (y-ay)*(bx-ax)
                    e1 = (x-bx)*(cy-by) - (y-by)*(cx-bx)
                    e2 = (x-cx)*(ay-cy) - (y-cy)*(ax-cx)
                    if (e0 >= 0 and e1 >= 0 and e2 >= 0) or (e0 <= 0 and e1 <= 0 and e2 <= 0):
                        p = (y*n+x)*4
                        pixels[p], pixels[p+1], pixels[p+2] = (t*47+53)%256, (t*91+37)%256, (t*29+131)%256


def main():
    mode, n = int(sys.argv[1]), int(sys.argv[2])
    count = n*n if mode == 0 else n if mode == 1 else 0
    a, b, c = array('d'), array('d'), array('d')
    with open(sys.argv[3], 'rb') as f:
        a.fromfile(f, count)
        b.fromfile(f, count)
        if mode == 1:
            c.fromfile(f, 32)
        if f.read(1):
            raise ValueError('trailing input')
    if mode == 0:
        c = array('d', [0.0]) * count
    pixels = bytearray(n*n*4 if mode >= 2 else 0)
    start = time.perf_counter_ns()
    run(mode, n, a, b, c, pixels)
    elapsed = time.perf_counter_ns() - start
    with open(sys.argv[4], 'wb') as f:
        if mode == 0:
            c.tofile(f)
        elif mode == 1:
            a.tofile(f)
            b.tofile(f)
        else:
            f.write(pixels)
    print(json.dumps({'elapsed_ns': elapsed}))

if __name__ == '__main__':
    main()
