#!/usr/bin/env python3
"""Matched single-threaded Benchmarks Game kernels and timing adapter."""
import json
import math
import sys
import time


def fannkuch(n):
    perm, work, count = list(range(n)), [0] * n, [0] * n
    r, maximum, checksum, positive = n, 0, 0, True
    while True:
        while r > 1:
            count[r - 1] = r
            r -= 1
        work[:] = perm
        flips = 0
        while work[0]:
            end = work[0]
            work[:end + 1] = work[end::-1]
            flips += 1
        maximum = max(maximum, flips)
        checksum += flips if positive else -flips
        while True:
            if r == n:
                return (checksum + 1) * 128 + maximum
            first = perm[0]
            for i in range(r):
                perm[i] = perm[i + 1]
            perm[r] = first
            count[r] -= 1
            if count[r]:
                break
            r += 1
        positive = not positive


def product(src, dst, n, transpose):
    for i in range(n):
        total = 0.0
        for j in range(n):
            k = i + j
            d = k * (k + 1) // 2 + (j if transpose else i) + 1
            total += src[j] / d
        dst[i] = total


def spectral(n):
    u, v, tmp = [1.0] * n, [0.0] * n, [0.0] * n
    for _ in range(10):
        product(u, tmp, n, False)
        product(tmp, v, n, True)
        product(v, tmp, n, False)
        product(tmp, u, n, True)
    uv = vv = 0.0
    for i in range(n):
        uv += u[i] * v[i]
        vv += v[i] * v[i]
    return int(math.sqrt(uv / vv) * 1e9 + 0.5)


def main():
    if len(sys.argv) != 6:
        raise ValueError('WORKLOAD SIZE EXPECTED WARMUP SAMPLES')
    name, n, expected, warmup, samples = sys.argv[1], *map(int, sys.argv[2:])
    if not ((name == 'fannkuch' and 1 <= n <= 12) or (name == 'spectral' and 1 <= n <= 5500)):
        raise ValueError('invalid workload/size')
    if warmup < 0 or samples < 1:
        raise ValueError('invalid counts')
    kernel = fannkuch if name == 'fannkuch' else spectral
    times = []
    for i in range(-warmup, samples):
        start = time.perf_counter_ns()
        result = kernel(n)
        elapsed = time.perf_counter_ns() - start
        if result != expected:
            raise ValueError(f'oracle mismatch: got {result} expected {expected}')
        if i >= 0:
            times.append(elapsed)
    print(json.dumps({'result': result, 'ns_per_step': times}))


if __name__ == '__main__':
    main()
