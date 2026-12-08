#!/usr/bin/env python3
"""Scalar Jacobi and Barnes-Hut implementations."""
from array import array
import json
import math
import sys
import time

class Node:
    __slots__ = ('x0', 'y0', 'width', 'mass', 'mx', 'my', 'body', 'children')
    def __init__(self, x0, y0, width):
        self.x0, self.y0, self.width = x0, y0, width
        self.mass = self.mx = self.my = 0.0
        self.body = -1
        self.children = [None] * 4

def quadrant(node, x, y):
    return (1 if x >= node.x0 + node.width * 0.5 else 0) + (2 if y >= node.y0 + node.width * 0.5 else 0)

def child(node, q):
    result = node.children[q]
    if result is None:
        half = node.width * 0.5
        result = Node(node.x0 + (half if q % 2 else 0.0), node.y0 + (half if q >= 2 else 0.0), half)
        node.children[q] = result
    return result

def insert(root, i, a, b, mass):
    node = root
    while True:
        old = node.body
        node.mass += mass[i]
        node.mx += mass[i] * a[i]
        node.my += mass[i] * b[i]
        if old == -1:
            node.body = i
            return
        if old >= 0:
            node.body = -2
            previous = child(node, quadrant(node, a[old], b[old]))
            previous.body, previous.mass = old, mass[old]
            previous.mx, previous.my = mass[old] * a[old], mass[old] * b[old]
        node = child(node, quadrant(node, a[i], b[i]))

def force(node, i, a, b, result):
    if node.body == i:
        return
    cx, cy = node.mx / node.mass, node.my / node.mass
    if node.body >= 0:
        cx, cy = a[node.body], b[node.body]
    dx, dy = cx - a[i], cy - b[i]
    dist2 = dx * dx + dy * dy
    contains = a[i] >= node.x0 and a[i] < node.x0 + node.width and b[i] >= node.y0 and b[i] < node.y0 + node.width
    if node.body >= 0 or (not contains and node.width * node.width < 0.25 * dist2):
        softened = dist2 + 0.0001
        scale = node.mass / (softened * math.sqrt(softened))
        result[0] += dx * scale
        result[1] += dy * scale
    else:
        for entry in node.children:
            if entry is not None:
                force(entry, i, a, b, result)

def kernel(mode, n, v):
    a, b, c, d, e, f, g = v
    if mode == 0:
        for step in range(200):
            src, dst = (a, b) if step % 2 == 0 else (b, a)
            for y in range(1, n - 1):
                for x in range(1, n - 1):
                    p = y * n + x
                    dst[p] = 0.25 * (src[p-n] + src[p+n] + src[p-1] + src[p+1])
    else:
        for step in range(3):
            root = Node(0.0, 0.0, 1.0)
            for i in range(n):
                insert(root, i, a, b, e)
            for i in range(n):
                result = [0.0, 0.0]
                force(root, i, a, b, result)
                f[i], g[i] = result
            for i in range(n):
                c[i] += f[i] * 0.0001
                d[i] += g[i] * 0.0001
                a[i] += c[i] * 0.0001
                b[i] += d[i] * 0.0001

def main():
    mode, n = int(sys.argv[1]), int(sys.argv[2])
    count = n if mode else n * n
    v = [array('d', [0.0]) * count for _ in range(7)]
    with open(sys.argv[3], 'rb') as f:
        for i in range(5 if mode else 1):
            v[i] = array('d'); v[i].fromfile(f, count)
        if f.read(1):
            raise ValueError('trailing input')
    start = time.perf_counter_ns()
    kernel(mode, n, v)
    elapsed = time.perf_counter_ns() - start
    with open(sys.argv[4], 'wb') as f:
        for data in v[:4 if mode else 1]:
            data.tofile(f)
    print(json.dumps({'elapsed_ns': elapsed}))

if __name__ == '__main__':
    main()
