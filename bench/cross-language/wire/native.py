#!/usr/bin/env python3
"""Python timing adapter; all codec work is implemented in codec.py."""
import json
from pathlib import Path
import sys
import time
sys.path.insert(0, str(Path(__file__).resolve().parent))
import codec


def main():
    if len(sys.argv) != 7:
        raise SystemExit(2)
    _, fmt, mode, source, expected, samples, warmup = sys.argv
    if fmt not in codec.FORMATS or mode not in ('encode', 'decode'):
        raise SystemExit(2)
    samples, warmup = int(samples), int(warmup)
    if samples < 1 or warmup < 0:
        raise SystemExit(2)
    source = Path(source).read_bytes()
    reject = expected == '-'
    expected = None if reject else Path(expected).read_bytes()
    operation = codec.encode if mode == 'encode' else codec.decode
    times = []
    for i in range(warmup + samples):
        start = time.perf_counter_ns()
        try:
            actual = operation(fmt, source)
        except codec.Invalid:
            actual = None
        elapsed = time.perf_counter_ns() - start
        if (actual is not None if reject else actual != expected):
            raise SystemExit(1)
        if i >= warmup:
            times.append(elapsed)
    print(json.dumps({'rejected': True} if reject else {'ns_per_step': times}))


if __name__ == '__main__':
    main()
