"""Independent columnar query specification and correctness oracle (not timed).

The oracle regenerates the table row by row and evaluates all three queries in a
single pass with dictionaries. It shares the data contract with the measured
ports but not their hash tables, so it checks results, not one implementation.
"""

MASK = 0xFFFFFFFF
SEED = 2463534242
GROUPS = 65536
REGIONS = 25
KEY_MULTIPLIER = 0x2545F491
HASH_MULTIPLIER = 0x9E3779B1
FNV_BASIS = 2166136261
FNV_PRIME = 16777619
MODES = ("filter", "aggregate", "join")
MAX_ROWS = 1 << 24


def dimension_rows(n):
    return max(1, n // 8)


def generator():
    x = SEED
    while True:
        x ^= (x << 13) & MASK
        x ^= x >> 17
        x ^= (x << 5) & MASK
        yield x


def dimension_key(j):
    return (j * KEY_MULTIPLIER) & 0x7FFFFFFF


def fold(h, *values):
    for v in values:
        h = ((h ^ v) * FNV_PRIME) & MASK
    return h


def table(n):
    """Yield the dimension (key, region) list, then fact rows as tuples."""
    if not 0 < n <= MAX_ROWS:
        raise ValueError(f"rows must be in 1..{MAX_ROWS}")
    m = dimension_rows(n)
    draw = generator()
    dimension = [(dimension_key(j), next(draw) % REGIONS) for j in range(m)]
    domain = m + m // 4

    def facts():
        for _ in range(n):
            cust = dimension_key(next(draw) % domain)
            grp = (next(draw) % GROUPS) * 7919 + 1
            quantity = next(draw) % 50 + 1
            price = next(draw) % 100000 + 100
            discount = next(draw) % 11
            date = next(draw) % 2557
            yield cust, grp, quantity, price, discount, date

    return dimension, facts()


def selected(quantity, discount, date):
    return 365 <= date < 1460 and 2 <= discount <= 8 and quantity < 30


def solve(n):
    """Return {mode: {"count", "total", "digest"}} for all three queries."""
    dimension, facts = table(n)
    lookup = {key: j for j, (key, _) in enumerate(dimension)}
    if len(lookup) != len(dimension):
        raise AssertionError("dimension keys must be unique")
    f_count = f_total = f_digest = 0
    j_count = j_total = j_digest = 0
    groups = {}
    for i, (cust, grp, quantity, price, discount, date) in enumerate(facts):
        revenue = price * (100 - discount)
        if selected(quantity, discount, date):
            f_count += 1
            f_total += revenue
            f_digest += fold(FNV_BASIS, i, revenue)
        g = groups.get(grp)
        if g is None:
            groups[grp] = [1, quantity, revenue, price, price]
        else:
            g[0] += 1
            g[1] += quantity
            g[2] += revenue
            if price < g[3]:
                g[3] = price
            if price > g[4]:
                g[4] = price
        j = lookup.get(cust)
        if j is not None:
            region = dimension[j][1]
            j_count += 1
            j_total += revenue * (region + 1)
            j_digest += fold(FNV_BASIS, i, j, region)
    a_total = a_digest = 0
    for key, (count, quantity, revenue, low, high) in groups.items():
        a_total += revenue
        a_digest += fold(FNV_BASIS, key, count, quantity, revenue & MASK, revenue >> 32, low, high)
    return {"filter": {"count": f_count, "total": f_total, "digest": f_digest & MASK},
            "aggregate": {"count": len(groups), "total": a_total, "digest": a_digest & MASK},
            "join": {"count": j_count, "total": j_total, "digest": j_digest & MASK}}
