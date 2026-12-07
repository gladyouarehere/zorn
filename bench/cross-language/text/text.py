"""CPython text workload. Allocation counters use the PyMem allocator API."""
import ctypes
import json
import os
import sys
import time


def csv(data):
    pos = state = total = 0
    fields = 1
    while pos < len(data):
        c = data[pos]
        if state == 2:
            if c == 34:
                if pos + 1 < len(data) and data[pos + 1] == 34:
                    total += 34
                    pos += 1
                else:
                    state = 3
            else:
                if c < 32 and c not in (10, 13) or c == 127:
                    return False, 0
                total += c
        elif c == 44:
            fields += 1
            state = 0
        elif c == 13 and pos + 1 < len(data) and data[pos + 1] == 10:
            if fields != 4:
                return False, 0
            total += fields * 13 + 257
            fields, state = 1, 0
            pos += 1
        elif c in (10, 13) or state == 3:
            return False, 0
        elif c == 34:
            if state:
                return False, 0
            state = 2
        else:
            if c < 32 or c == 127:
                return False, 0
            state = 1
            total += c
        pos += 1
    if state == 2:
        return False, 0
    if state or fields != 1:
        if fields != 4:
            return False, 0
        total += fields * 13 + 257
    return True, total


def number(s, maximum):
    if not s:
        raise ValueError("number")
    value = 0
    for c in s:
        if c < 48 or c > 57 or value > (maximum - (c - 48)) // 10:
            raise ValueError("number")
        value = value * 10 + c - 48
    return value


def logparse(data):
    total = 0
    try:
        for line in data.splitlines(keepends=True):
            if not line.endswith(b'\n'):
                return False, 0
            record = line[:-1]
            ip, rest = record.split(b' - ', 1)
            parts = ip.split(b'.')
            if len(parts) != 4 or any(len(p) > 3 or number(p, 255) > 255 for p in parts):
                return False, 0
            user, rest = rest.split(b' [', 1)
            if not user or any(c in user for c in b' \r\n'):
                return False, 0
            date, rest = rest.split(b'] "', 1)
            if not date or any(c in date for c in b'[]\r\n'):
                return False, 0
            method, rest = rest.split(b' ', 1)
            if not method or not all(65 <= c <= 90 for c in method):
                return False, 0
            path, rest = rest.split(b' ', 1)
            if not path or b'\r' in path or b'\n' in path or not rest.startswith(b'HTTP/1.1" '):
                return False, 0
            status, count = rest[10:].split(b' ', 1)
            if len(status) != 3:
                return False, 0
            status = number(status, 599)
            if status < 100:
                return False, 0
            count = number(count, 4294967295)
            total += sum(line) + 257 + status * 13 + count
    except ValueError:
        return False, 0
    return True, total


def kernel(data, op):
    try:
        text = data.decode('utf-8', errors='strict')
    except UnicodeDecodeError:
        return False, 0
    if op == 0:
        return True, len(data)
    if op == 1:
        pos = total = 0
        while True:
            found = data.find(b'needle', pos)
            if found < 0:
                return True, total
            total += found + 257
            pos = found + 6
    if op == 2:
        pos = total = 0
        while pos < len(data):
            end = min(pos + 4096, len(data))
            while end < len(data) and data[end] & 0xC0 == 0x80:
                end += 1
            part = data[pos:end]
            total += len(part) + part[0]
            pos = end
        return True, total
    if op == 3:
        return True, sum(map(ord, text))
    if op == 4:
        return csv(data)
    if op == 5:
        return logparse(data)
    raise ValueError("operation")


def main():
    if len(sys.argv) != 5:
        raise ValueError("usage")
    with open(sys.argv[1], 'rb') as f:
        data = f.read()
    op, warmup, samples = map(int, sys.argv[2:])
    if not 0 <= op <= 5 or warmup < 0 or samples < 1:
        raise ValueError("arguments")
    counter = None
    if os.environ.get('TEXT_ALLOC_PROFILE', '1') != '0':
        counter = ctypes.CDLL(os.environ['TEXT_PY_COUNTER'])
        counter.text_alloc_install()
        counter.text_alloc_stop.argtypes = [ctypes.c_uint]
        counter.text_alloc_stop.restype = ctypes.c_uint64
        counter.text_alloc_read.argtypes = [ctypes.c_uint]
        counter.text_alloc_read.restype = ctypes.c_uint64
    times, counts = [], []
    expected = None
    for i in range(warmup + samples):
        start = time.perf_counter_ns()
        got = kernel(data, op)
        ns = time.perf_counter_ns() - start
        if expected is not None and got != expected:
            raise ValueError("unstable result")
        expected = got
        if i >= warmup:
            # Count on a separate run, so instrumentation does not distort timing.
            if counter:
                counter.text_alloc_start()
                counted = kernel(data, op)
                raw = counter.text_alloc_stop(0)
                mem = counter.text_alloc_read(1)
                obj = counter.text_alloc_read(2)
                if counted != expected:
                    raise ValueError("counted result differs")
                counts.append({"raw": raw, "mem": mem, "object": obj})
            times.append(ns)
    print(json.dumps({"accepted": expected[0], "checksum": expected[1], "ns_per_step": times,
                      "python_allocator_calls": counts}))


if __name__ == '__main__':
    main()
