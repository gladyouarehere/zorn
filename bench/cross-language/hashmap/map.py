#!/usr/bin/env python3
import json
import sys
import time

MASK = 0xffffffff


def fingerprint(mapping):
    total = 0
    for key, value in mapping.items():
        h = 2166136261
        for byte in key.encode("ascii"):
            h = ((h ^ byte) * 16777619) & MASK
        total = (total + (h ^ value)) & MASK
    return total


def main():
    n, op = map(int, sys.argv[1:])
    if n <= 0 or n >= 1000000 or op < 0 or op > 7:
        raise ValueError("invalid input")
    keys = [f"{i:08x}" for i in range(2 * n)]
    bands = n.bit_length()
    random = 1
    ranks = []
    for _ in range((n + 1) // 2):
        random = (random * 1664525 + 1013904223) & MASK
        band = (random >> 8) % bands
        random = (random * 1664525 + 1013904223) & MASK
        width = 1 << band
        ranks.append((width - 1 + (random >> 8) % width) % n)
    mapping = {} if op == 0 else {keys[i]: i + 1 for i in range(n)}
    result = 0
    start = time.perf_counter_ns()
    if op == 0:
        for i in range(n): mapping[keys[i]] = i + 1; result += 1
    elif op == 1:
        for i in range(n): result = (result + mapping[keys[i]]) & MASK
    elif op == 2:
        for i in range(n): result += keys[n + i] not in mapping
    elif op == 3:
        for i in range(n):
            rank = ranks[i // 2]
            if i % 2 == 0: result = (result + mapping[keys[rank]]) & MASK
            else: result = (result + (keys[n + rank] not in mapping)) & MASK
    elif op == 4:
        for i in range(n):
            value = mapping[keys[i]] + 1
            mapping[keys[i]] = value
            result = (result + value) & MASK
    elif op == 5:
        for i in range(n):
            del mapping[keys[i]]
            mapping[keys[i]] = i + 2
            result += 1
    elif op == 6:
        for i in range(n):
            if mapping.pop(keys[i], None) is not None: result += 1
    else:
        result = fingerprint(mapping)
    ns = time.perf_counter_ns() - start
    if len(mapping) != (0 if op == 6 else n): raise ValueError("incorrect size")
    print(json.dumps({"result": result, "fingerprint": fingerprint(mapping), "ns": ns}))


if __name__ == "__main__":
    main()
