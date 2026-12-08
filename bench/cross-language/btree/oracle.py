"""Expected results of the B+ tree benchmark, computed without the benchmarked programs.

Digests come from a sorted key list. The tree shapes (height, node and leaf
counts) come from `Model`, a Python B+ tree with the split, borrow and merge
rules of README.md; `check_invariants` validates the model itself.
"""
from bisect import bisect_left, bisect_right
import hashlib
import struct

MAX_KEYS = 63
MIN_KEYS = 31
SCAN_LEN = 100
PAGE = 4096
RECORD = 32
TORN = 20
WAL_MAGIC = 0x57414C31
OP_PUT, OP_DEL = 1, 2
FNV_INIT = 2166136261
MASK = 0xFFFFFFFF


def key_of(i):
    return (i * 2654435761) & MASK


def val_of(k):
    return k ^ 0x5BD1E995


def fnv(h, x):
    return ((h ^ (x & MASK)) * 16777619) & MASK


class Node:
    __slots__ = ("leaf", "keys", "vals", "kids", "next")

    def __init__(self, leaf):
        self.leaf = leaf
        self.keys, self.vals, self.kids, self.next = [], [], [], None


class Model:
    def __init__(self):
        self.root = Node(True)

    def _split(self, parent, i):
        c = parent.kids[i]
        r = Node(c.leaf)
        if c.leaf:
            r.keys, c.keys = c.keys[32:], c.keys[:32]
            r.vals, c.vals = c.vals[32:], c.vals[:32]
            r.next, c.next = c.next, r
            sep = r.keys[0]
        else:
            sep = c.keys[31]
            r.keys, c.keys = c.keys[32:], c.keys[:31]
            r.kids, c.kids = c.kids[32:], c.kids[:32]
        parent.keys.insert(i, sep)
        parent.kids.insert(i + 1, r)

    def put(self, k, v):
        if len(self.root.keys) == MAX_KEYS:
            r = Node(False)
            r.kids = [self.root]
            self.root = r
            self._split(r, 0)
        n = self.root
        while not n.leaf:
            i = bisect_right(n.keys, k)
            if len(n.kids[i].keys) == MAX_KEYS:
                self._split(n, i)
                if k >= n.keys[i]:
                    i += 1
            n = n.kids[i]
        pos = bisect_left(n.keys, k)
        if pos < len(n.keys) and n.keys[pos] == k:
            n.vals[pos] = v
            return False
        n.keys.insert(pos, k)
        n.vals.insert(pos, v)
        return True

    def _fill(self, p, i):
        kids = p.kids
        if i > 0 and len(kids[i - 1].keys) > MIN_KEYS:
            left, c = kids[i - 1], kids[i]
            if c.leaf:
                c.keys.insert(0, left.keys.pop())
                c.vals.insert(0, left.vals.pop())
                p.keys[i - 1] = c.keys[0]
            else:
                c.keys.insert(0, p.keys[i - 1])
                c.kids.insert(0, left.kids.pop())
                p.keys[i - 1] = left.keys.pop()
            return i
        if i < len(p.keys) and len(kids[i + 1].keys) > MIN_KEYS:
            c, right = kids[i], kids[i + 1]
            if c.leaf:
                c.keys.append(right.keys.pop(0))
                c.vals.append(right.vals.pop(0))
                p.keys[i] = right.keys[0]
            else:
                c.keys.append(p.keys[i])
                c.kids.append(right.kids.pop(0))
                p.keys[i] = right.keys.pop(0)
            return i
        j = i if i < len(p.keys) else i - 1
        left, right = kids[j], kids[j + 1]
        if left.leaf:
            left.keys += right.keys
            left.vals += right.vals
            left.next = right.next
        else:
            left.keys += [p.keys[j]] + right.keys
            left.kids += right.kids
        del p.keys[j]
        del p.kids[j + 1]
        return j

    def delete(self, k):
        n = self.root
        found = False
        while not n.leaf:
            i = bisect_right(n.keys, k)
            if len(n.kids[i].keys) == MIN_KEYS:
                i = self._fill(n, i)
            n = n.kids[i]
        pos = bisect_left(n.keys, k)
        if pos < len(n.keys) and n.keys[pos] == k:
            del n.keys[pos]
            del n.vals[pos]
            found = True
        if not self.root.leaf and not self.root.keys:
            self.root = self.root.kids[0]
        return found

    def shape(self):
        nodes = leaves = height = 0
        stack = [(self.root, 1)]
        while stack:
            n, depth = stack.pop()
            nodes += 1
            if n.leaf:
                leaves += 1
                height = max(height, depth)
            else:
                stack.extend((c, depth + 1) for c in n.kids)
        return {"height": height, "nodes": nodes, "leaves": leaves}

    def items(self):
        n = self.root
        while not n.leaf:
            n = n.kids[0]
        while n:
            yield from zip(n.keys, n.vals)
            n = n.next


def check_invariants(model):
    """Raises AssertionError unless `model` is a valid B+ tree of this benchmark."""
    leaves = []

    def walk(n, lo, hi, depth, is_root):
        assert len(n.keys) <= MAX_KEYS
        assert is_root or len(n.keys) >= MIN_KEYS
        assert n.keys == sorted(n.keys) and len(set(n.keys)) == len(n.keys)
        assert all((lo is None or k >= lo) and (hi is None or k < hi) for k in n.keys)
        if n.leaf:
            assert len(n.vals) == len(n.keys) and not n.kids
            leaves.append((n, depth))
            return
        assert len(n.kids) == len(n.keys) + 1 and (is_root is False or n.keys)
        bounds = [lo, *n.keys, hi]
        for i, c in enumerate(n.kids):
            walk(c, bounds[i], bounds[i + 1], depth + 1, False)

    walk(model.root, None, None, 1, True)
    assert len({d for _, d in leaves}) == 1, "leaves at different depths"
    for (a, _), (b, _) in zip(leaves, leaves[1:]):
        assert a.next is b, "leaf chain out of order"
    assert leaves[-1][0].next is None


def tree_check(model):
    h, count = FNV_INIT, 0
    for k, v in model.items():
        h = fnv(fnv(h, k), v)
        count += 1
    return {**model.shape(), "count": count, "fnv": h}


def digest(pairs):
    h, count = FNV_INIT, 0
    for k, v in pairs:
        h = fnv(fnv(h, k), v)
        count += 1
    return count, h


def memory_check(n):
    """The `check` object every memory-mode round must report for N keys."""
    model = Model()
    for i in range(n):
        k = key_of(i)
        assert model.put(k, val_of(k))
    inserted = tree_check(model)
    keys = sorted(key_of(i) for i in range(n))
    present = set(keys)
    hits, lookup = 0, FNV_INIT
    for j in range(n):
        k = key_of(n + j) if j % 4 == 3 else key_of(j)
        if k in present:
            hits += 1
            lookup = fnv(lookup, val_of(k))
    scans, entries, scan = n // SCAN_LEN, 0, FNV_INIT
    for j in range(scans):
        pos = bisect_left(keys, key_of(j * 7919 % n))
        for k in keys[pos:pos + SCAN_LEN]:
            scan = fnv(fnv(scan, k), val_of(k))
            entries += 1
    count, full = digest((k, val_of(k)) for k in keys)
    assert (count, full) == (inserted["count"], inserted["fnv"])
    removed = sum(model.delete(key_of(j)) for j in range(0, n, 2))
    deleted = tree_check(model)
    survivors = sorted(key_of(j) for j in range(1, n, 2))
    assert (deleted["count"], deleted["fnv"]) == digest((k, val_of(k)) for k in survivors)
    return {"inserted": inserted, "lookup": {"hits": hits, "fnv": lookup},
            "scan": {"scans": scans, "entries": entries, "fnv": scan},
            "full_scan": {"count": count, "fnv": full}, "delete": {"removed": removed},
            "deleted": deleted}


def record(op, k, v, seq):
    h = FNV_INIT
    for x in (WAL_MAGIC, op, k & MASK, k >> 32, v & MASK, v >> 32, seq):
        h = fnv(h, x)
    return struct.pack("<IIQQII", WAL_MAGIC, op, k, v, seq & MASK, h)


def wal_bytes(n):
    """The WAL file every wal-mode round leaves behind, torn tail included."""
    out = bytearray()
    seq = 0
    for i in range(n):
        out += record(OP_PUT, key_of(i), val_of(key_of(i)), seq)
        seq += 1
    for j in range(0, n, 2):
        out += record(OP_DEL, key_of(j), 0, seq)
        seq += 1
    out += record(OP_PUT, key_of(n), val_of(key_of(n)), seq)[:TORN]
    return bytes(out)


def wal_check(n, group, deleted):
    """The `check` object of a wal-mode round; `deleted` is memory_check(n)["deleted"]."""
    records = n + (n + 1) // 2
    fsyncs = 0 if group == 0 else -(-records // group)
    return {"written": {"records": records, "bytes": records * RECORD + TORN, "fsyncs": fsyncs},
            "live": deleted, "recovered": {"records": records, "torn_bytes": TORN},
            "recovered_tree": deleted}


def wal_sha256(n):
    return hashlib.sha256(wal_bytes(n)).hexdigest()
