"""Independent, pixel-oriented reference for the benchmark scenes.

This intentionally tests triangles back to front per pixel, unlike the
triangle-at-a-time benchmark implementations.
"""
import hashlib
import math


def triangle(t, n):
    return ((t*113+31)%n, (t*71+17)%n, (t*53+n//2)%n, (t*137+n//3)%n,
            (t*97+n//4)%n, (t*179+n//2)%n)


def raster(n):
    triangles = [triangle(t,n) for t in range(16)]
    data = bytearray()
    for y in range(n):
        for x in range(n):
            color = (12,18,30)
            for t in range(15,-1,-1):
                ax,ay,bx,by,cx,cy = triangles[t]
                if not (min(ax,bx,cx) <= x <= max(ax,bx,cx) and min(ay,by,cy) <= y <= max(ay,by,cy)):
                    continue
                e0 = (x-ax)*(by-ay)-(y-ay)*(bx-ax)
                e1 = (x-bx)*(cy-by)-(y-by)*(cx-bx)
                e2 = (x-cx)*(ay-cy)-(y-cy)*(ax-cx)
                if (e0 >= 0 and e1 >= 0 and e2 >= 0) or (e0 <= 0 and e1 <= 0 and e2 <= 0):
                    color = ((t*47+53)%256,(t*91+37)%256,(t*29+131)%256)
                    break
            data.extend((*color,255))
    return bytes(data)


def ray(n):
    data = bytearray()
    for y in range(n):
        for x in range(n):
            dx = ((2*x+1)/n-1.0)-0.12
            dy = ((2*y+1)/n-1.0)+0.07
            disc = 1.0-dx*dx-dy*dy
            if disc <= 0.0:
                color = (12,18,30)
            else:
                light = max(0.0,0.3*dx-0.4*dy+0.8*math.sqrt(disc))
                shade = 0.2+0.8*light
                color = (int(220.0*shade),int(140.0*shade),int(80.0*shade))
            data.extend((*color,255))
    return bytes(data)

if __name__ == '__main__':
    for mode in ('ray','raster'):
        for size in (32,512):
            print(mode, size, hashlib.sha256(globals()[mode](size)).hexdigest(), flush=True)
