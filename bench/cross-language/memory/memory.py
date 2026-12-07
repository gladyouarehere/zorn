"""CPython implementation of the retained and short-lived block tables."""
import json
import sys
import time

count, warmup, samples = map(int, sys.argv[1:])


def make_table():
    table = []
    for _ in range(count):
        block = bytearray(4096)
        block[0], block[-1] = 1, 2
        table.append(block)
    return table


def checksum(table):
    return sum(block[0] + block[-1] for block in table)


def checkpoint(phase, table):
    print(json.dumps({"phase": phase, "checksum": checksum(table)}), flush=True)
    if sys.stdin.readline() != "\n":
        raise RuntimeError("checkpoint closed")


expected = 3 * count
retained = make_table()
assert checksum(retained) == expected
checkpoint("retained", retained)
transient = make_table()
assert checksum(transient) == expected
checkpoint("transient", transient)
transient = None
times = []
for i in range(warmup + samples):
    start = time.perf_counter_ns()
    transient = make_table()
    assert checksum(transient) == expected
    transient = None
    elapsed = time.perf_counter_ns() - start
    if i >= warmup:
        times.append(elapsed)
result = checksum(retained)
assert result == expected
print(json.dumps({"checksum": result, "cycle_ns": times}), flush=True)
