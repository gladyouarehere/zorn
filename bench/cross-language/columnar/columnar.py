"""Columnar query benchmark: CPython port. See README.md for the contract.

usage: python3 -IB columnar.py ROWS MODE WARMUP ITERATIONS   (MODE 0 filter, 1 aggregate, 2 join)

Columns and output vectors are array('I'); hash tables are zeroed array('I')
slot arrays with linear probing, the same physical plan as the other ports.
"""

import sys
import time
from array import array

GROUPS = 65536
KEY_MULTIPLIER = 0x2545F491
HASH_MULTIPLIER = 0x9E3779B1
FNV_BASIS = 2166136261
FNV_PRIME = 16777619
MASK = 0xFFFFFFFF
USAGE = "usage: columnar ROWS MODE WARMUP ITERATIONS"


def fail(what):
    sys.stderr.write(f"columnar: {what}\n")
    sys.exit(2)


class Table:
    def __init__(self, n):
        self.n = n
        self.m = m = max(1, n // 8)
        cust, grp, quantity, price, discount, date = (array("I") for _ in range(6))
        dkey, region = array("I"), array("I")
        x = 2463534242
        for j in range(m):
            x ^= (x << 13) & MASK
            x ^= x >> 17
            x ^= (x << 5) & MASK
            dkey.append((j * KEY_MULTIPLIER) & 0x7FFFFFFF)
            region.append(x % 25)
        domain = m + m // 4
        for _ in range(n):
            x ^= (x << 13) & MASK
            x ^= x >> 17
            x ^= (x << 5) & MASK
            cust.append(((x % domain) * KEY_MULTIPLIER) & 0x7FFFFFFF)
            x ^= (x << 13) & MASK
            x ^= x >> 17
            x ^= (x << 5) & MASK
            grp.append((x % GROUPS) * 7919 + 1)
            x ^= (x << 13) & MASK
            x ^= x >> 17
            x ^= (x << 5) & MASK
            quantity.append(x % 50 + 1)
            x ^= (x << 13) & MASK
            x ^= x >> 17
            x ^= (x << 5) & MASK
            price.append(x % 100000 + 100)
            x ^= (x << 13) & MASK
            x ^= x >> 17
            x ^= (x << 5) & MASK
            discount.append(x % 11)
            x ^= (x << 13) & MASK
            x ^= x >> 17
            x ^= (x << 5) & MASK
            date.append(x % 2557)
        self.cust, self.grp, self.quantity, self.price = cust, grp, quantity, price
        self.discount, self.date, self.dkey, self.region = discount, date, dkey, region


def bits_for(cap):
    return cap.bit_length() - 1


def capacity(entries):
    cap = 1
    while cap < 2 * entries:
        cap *= 2
    return cap


def filter_query(t):
    date, discount, quantity, price = t.date, t.discount, t.quantity, t.price
    sel = array("I")
    push = sel.append
    for i in range(t.n):
        d = date[i]
        if 365 <= d < 1460 and 2 <= discount[i] <= 8 and quantity[i] < 30:
            push(i)
    total = digest = 0
    for i in sel:
        rev = price[i] * (100 - discount[i])
        total += rev
        h = ((FNV_BASIS ^ i) * FNV_PRIME) & MASK
        digest += ((h ^ rev) * FNV_PRIME) & MASK
    return len(sel), total, digest & MASK


def aggregate_query(t):
    n = t.n
    cap = capacity(min(n, GROUPS))
    shift = 32 - bits_for(cap)  # shift 32 sends every key to slot 0 when cap is 1
    mask = cap - 1
    slots = array("I", bytes(4 * cap))
    key, count, qty, low, high = (array("I") for _ in range(5))
    total_revenue = []  # Python ints: exact 64-bit sums
    grp, quantity, price, discount = t.grp, t.quantity, t.price, t.discount
    for i in range(n):
        k = grp[i]
        s = ((k * HASH_MULTIPLIER) & MASK) >> shift
        g = slots[s]
        while g and key[g - 1] != k:
            s = (s + 1) & mask
            g = slots[s]
        p = price[i]
        rev = p * (100 - discount[i])
        if not g:
            slots[s] = len(key) + 1
            key.append(k)
            count.append(1)
            qty.append(quantity[i])
            low.append(p)
            high.append(p)
            total_revenue.append(rev)
        else:
            g -= 1
            count[g] += 1
            qty[g] += quantity[i]
            total_revenue[g] += rev
            if p < low[g]:
                low[g] = p
            if p > high[g]:
                high[g] = p
    total = digest = 0
    for g in range(len(key)):
        h = FNV_BASIS
        sum_revenue = total_revenue[g]
        for v in (key[g], count[g], qty[g], sum_revenue & MASK, sum_revenue >> 32, low[g], high[g]):
            h = ((h ^ v) * FNV_PRIME) & MASK
        digest += h
        total += sum_revenue
    return len(key), total, digest & MASK


def join_query(t):
    n, m = t.n, t.m
    cap = capacity(m)
    shift = 32 - bits_for(cap)
    mask = cap - 1
    slots = array("I", bytes(4 * cap))
    dkey, cust, region, price, discount = t.dkey, t.cust, t.region, t.price, t.discount
    for j in range(m):
        s = ((dkey[j] * HASH_MULTIPLIER) & MASK) >> shift
        while slots[s]:
            s = (s + 1) & mask
        slots[s] = j + 1
    left, right = array("I"), array("I")
    push_left, push_right = left.append, right.append
    for i in range(n):
        k = cust[i]
        s = ((k * HASH_MULTIPLIER) & MASK) >> shift
        e = slots[s]
        while e:
            if dkey[e - 1] == k:
                push_left(i)
                push_right(e - 1)
                break
            s = (s + 1) & mask
            e = slots[s]
    total = digest = 0
    for i, j in zip(left, right):
        r = region[j]
        total += price[i] * (100 - discount[i]) * (r + 1)
        h = ((FNV_BASIS ^ i) * FNV_PRIME) & MASK
        h = ((h ^ j) * FNV_PRIME) & MASK
        digest += ((h ^ r) * FNV_PRIME) & MASK
    return len(left), total, digest & MASK


def arg(s, maximum):
    if not s or not all("0" <= c <= "9" for c in s) or int(s) > maximum:
        fail(USAGE)
    return int(s)


def main(argv):
    if len(argv) != 4:
        fail(USAGE)
    n, mode = arg(argv[0], 1 << 24), arg(argv[1], 2)
    warmup, iterations = arg(argv[2], 1000), arg(argv[3], 1000)
    if not n:
        fail("ROWS must be positive")
    run = (filter_query, aggregate_query, join_query)[mode]
    clock = time.perf_counter_ns
    start = clock()
    t = Table(n)
    generate_ns = clock() - start
    for _ in range(warmup):
        run(t)
    elapsed, counts, totals, digests = [], [], [], []
    for _ in range(iterations):
        start = clock()
        count, total, digest = run(t)
        elapsed.append(clock() - start)
        counts.append(count)
        totals.append(total)
        digests.append(digest)
    fields = (("elapsed_ns", elapsed), ("counts", counts), ("totals", totals), ("digests", digests))
    body = "".join(f',"{name}":[{",".join(map(str, values))}]' for name, values in fields)
    mode_name = ("filter", "aggregate", "join")[mode]
    sys.stdout.write(f'{{"rows":{n},"mode":"{mode_name}","generate_ns":{generate_ns}{body}}}\n')


if __name__ == "__main__":
    main(sys.argv[1:])
