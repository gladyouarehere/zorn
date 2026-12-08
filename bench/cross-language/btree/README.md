# Embedded B+ tree key-value store and WAL recovery

`../btree_bench.py` compares one in-memory B+ tree key-value engine and its
write-ahead log (WAL) in Zorn, C, C++, Rust, Go, Java and Node.js.

| Mode | Phase | What is timed | Throughput unit |
|---|---|---|---|
| `memory` | `insert` | N inserts of new keys | inserts/s |
| | `lookup` | N point lookups, 75 % hits | lookups/s |
| | `scan` | N/100 range scans of up to 100 entries each | scans/s (and entries/s) |
| | `full_scan` | one in-order scan of the whole tree | entries/s |
| | `delete` | ⌈N/2⌉ deletes of present keys | deletes/s |
| `wal` | `wal_write` | the same N inserts and ⌈N/2⌉ deletes, each appended to the WAL before it is applied to the tree | records/s, MiB/s, fdatasyncs/s |
| | `recovery` | read the WAL from disk and replay it into a fresh tree, stopping at the torn tail | records/s, MiB/s |

The WAL runs in two durability tiers: **buffered** (`GROUP` 0: full 4 KiB pages are
written, nothing is synced) and **group commit** (`GROUP` g: the pending page is
written and `fdatasync`ed after every g records). N defaults to 100,000.

```sh
bench/docker/run.sh test
# Choose an allowed CPU with `taskset -pc $$`; 5 is only an example.
# --io-dir puts the WAL on a real host filesystem (mounted at /io-work).
mkdir -p "$HOME/btree-io"
bench/docker/run.sh --cpu 5 --io-dir "$HOME/btree-io" -- \
  python3 -IB bench/cross-language/btree_bench.py --cpu 5 > btree.json
# Quick, non-qualifying check of two implementations:
bench/docker/run.sh --cpu 5 -- python3 -IB bench/cross-language/btree_bench.py --cpu 5 \
  --implementations C Rust --n 10000 --rounds 1 --sync-groups 64
```

Each implementation runs in a separate process per mode and tier, so the peak
RSS reported by `wait4` (`../storage_rss.c`) belongs to that mode alone. A
process runs `--warmup-rounds` (default 1) plus `--rounds` (default 10)
throughput rounds, each on a fresh tree, without reading the clock inside a
phase. It then runs one **latency round** that reads the monotonic clock before
and after every operation (every insert, lookup, scan, delete and WAL mutation,
and every page write plus `fdatasync`). The p50, p95, p99 and maximum come only
from that round, so per-operation clock reads never slow the throughput rounds.
The report gives every round, the median, mean, minimum and maximum of the
timed rounds, and the throughput at the median (for Zorn, at the mean; see
below).

## Workload

Keys and values are unsigned integers below 2³², stored in 64-bit slots:

- key `i` is `(i × 2654435761) mod 2³²`, a bijection, so keys `0 … 2N−1` are distinct
  and arrive in a scattered order;
- the value of key `k` is `k XOR 0x5bd1e995`;
- the digest folds 32-bit words: `h = ((h XOR x) × 16777619) mod 2³²`, starting
  at 2166136261, over each visited key and then its value.

| Phase | Operations |
|---|---|
| insert | put key `i` for `i` in `0 … N−1` |
| lookup | for `j` in `0 … N−1`: get key `N+j` (absent) when `j mod 4 = 3`, else key `j`; fold each found value |
| scan | for `j` in `0 … N/100−1`: fold up to 100 entries with key ≥ key `(j × 7919) mod N` |
| full scan | fold every entry from the leftmost leaf along the leaf chain |
| delete | delete key `j` for every even `j` in `0 … N−1` |

## Tree

All implementations are line-by-line ports of `btree.c` and must produce the
same tree shape:

- One node type for leaves and internal nodes: a leaf flag, a key count, 63
  64-bit keys, 63 64-bit values, 64 child links and a next-leaf link. Every
  node carries all of them. Non-root nodes hold 31 to 63 keys.
- An internal node's child `i` covers keys `k` with `keys[i−1] ≤ k < keys[i]`.
- **Insert** splits full nodes top-down: a full root gets a new root first, and
  a full child is split before the descent enters it. A leaf split keeps 32
  keys left, moves 31 right, links the new leaf into the chain and copies the
  right leaf's first key up. An internal split keeps 31 keys left, moves key 31
  up and 31 keys right. An existing key is updated in place.
- **Delete** fills minimal nodes top-down: before the descent enters a child with
  31 keys it borrows one key from the left sibling, else from the right sibling,
  else merges with the right sibling, else with the left one. Leaf borrows
  update the parent separator to the right node's first key; internal borrows
  rotate through the parent. A merged-away node is freed. An internal root left
  with no keys is replaced by its only child.
- **Range scans** descend to the leaf covering the start key and follow the
  leaf chain.

Memory management is each language's usual one: `malloc`/`free` in C,
`new`/`delete` in C++, a `Vec<Node>` arena with `u32` indices and a free list in
safe Rust, garbage-collected objects in Go, Java and Node.js (whose keys and
values are `Float64Array`s), and an `Arena<Node>` with `Handle<Node>` links,
released with `arena_free`, in Zorn.

Every round reports the tree's height, node and leaf counts and its full-scan
digest after the inserts and after the deletes, the lookup and scan digests and
the number of deleted keys. The harness compares each with `oracle.py`, which
computes the digests from a sorted key list and the shapes from an independent
Python model of the same tree; `test_btree.py` checks that model's B+ tree
invariants under random operations.

## Write-ahead log

Each mutation becomes one 32-byte little-endian record:

| Offset | Field |
|---|---|
| 0 | u32 magic `0x57414C31` |
| 4 | u32 operation: 1 put, 2 delete |
| 8 | u64 key |
| 16 | u64 value (0 for a delete) |
| 24 | u32 sequence number, counting from 0 |
| 28 | u32 check: the digest fold over magic, operation, key low and high words, value low and high words, sequence |

Records collect in a 4,096-byte page buffer, so a full page is one `write` of
128 records. In a group-commit tier the pending bytes are written and
`fdatasync`ed after every g records, and once more at the end if the last group
is partial; the buffered tier writes the final partial page and never syncs.
The comparison programs use `fdatasync` (C, C++), `File::sync_data` (Rust),
`syscall.Fdatasync` (Go), `FileChannel.force(false)` (Java) and
`fs.fdatasyncSync` (Node.js). After the last record each round simulates a
crash during the next write: the first 20 bytes of the following record reach
the file, and the file is closed.

Recovery opens the file read-only, reads at most 4,096 bytes per call, carries
partial records across reads, verifies each record's magic, sequence number and
check, applies it to a fresh tree, and reports the 20 torn bytes it ignored at
the end. The harness requires the recovered tree's shape and digest to equal
both the tree built while writing and the oracle, and the SHA-256 of the WAL
file left by the last round to equal the oracle's byte image.

## Zorn

`btree.zorn` is a run-once program (a main block), because the files imports
of DESIGN.md §10.6.20 are run-once only. It runs through `zorn run` with the
production `zorn-host`; the harness sets `ZORN_FILES_ROOT` to the WAL directory
and the program opens `btree.wal` beneath it. Each `zorn_files_write` or
`zorn_files_read` call moves at most 4,096 bytes, which is why every
implementation uses 4 KiB pages.

The program times itself with `zorn_clock_now_ns`, which returns the host's
published monotonic reading. The host's guard thread refreshes it once per
millisecond (`CLOCK_REFRESH_NS` in `runtime/src/guard.c`), so a Zorn phase reads
a whole number of 1 ms steps, and a phase shorter than a step often reads 0.
The harness therefore:

- accepts 0 ns phase times from Zorn only;
- computes Zorn's throughput from the **mean** of the timed rounds, which is
  unbiased when phase starts fall at random between clock steps, and reports
  none (`null`, "below clock resolution") when every round read 0;
- reports Zorn's per-operation latencies as `unsupported`, keeping the raw
  values under `raw`.

At 100,000 keys the scan and full-scan phases take well under 1 ms, so their
Zorn figures carry a large sampling error even with 10 rounds; the other
phases take several milliseconds. A finer clock is requested in `tk-64463f`.

Zorn has no `fsync` or `fdatasync` import, so its group-commit tiers are
reported as `unsupported`; its buffered WAL and recovery are measured like the
others. The peak RSS of a Zorn process is that of `zorn run` and the host it
waits for (the larger of the two, as `wait4` reports it).

## Reference run

The [raw run](../btree-reference-run.json) was recorded on 8 December 2026 from
revision `1c73833` (the branch before its final rebase onto `main`; the
recorded `source_sha256` values identify the measured benchmark sources, and
only this README has changed since) with the default parameters (N = 100,000, one warmup and ten
timed rounds, group commit every 128 records) on CPU 10 of an Intel Core Ultra 7
255H (`powersave` governor). The WAL lived on a btrfs `--io-dir` (zstd
compression, NVMe SSD). The load average was 12.3 at the start and 14.5 at the
end. Other agents' builds and tests kept every CPU busy, including CPU 10 before
the run, so treat differences of 10–20 % as noise. Each implementation ran once,
in the order of the table. Every round of every implementation matched the
oracle's digests and tree shapes, and every WAL file matched the oracle's SHA-256.

| Measure | Zorn | C | C++ | Rust | Go | Java | Node.js |
|---|---:|---:|---:|---:|---:|---:|---:|
| insert (M/s) | 4.95 | 9.59 | 10.20 | 10.77 | 7.92 | 3.71 | 5.35 |
| lookup (M/s) | 8.71 | 11.33 | 11.72 | 10.78 | 10.28 | 4.98 | 6.59 |
| range scan of 100 (k/s) | < 1 ms † | 2,573 | 2,711 | 2,659 | 2,323 | 2,428 | 1,123 |
| full scan (M entries/s) | < 1 ms † | 333 | 348 | 359 | 295 | 333 | 136 |
| delete (M/s) | 6.89 | 9.64 | 9.86 | 9.59 | 7.93 | 3.70 | 5.17 |
| insert p95 / p99 (ns) | ‡ | 141 / 222 | 148 / 246 | 144 / 214 | 177 / 353 | 334 / 496 | 411 / 1,126 |
| lookup p95 / p99 (ns) | ‡ | 132 / 213 | 132 / 145 | 129 / 142 | 151 / 245 | 278 / 372 | 344 / 498 |
| delete p95 / p99 (ns) | ‡ | 155 / 222 | 147 / 198 | 161 / 210 | 208 / 274 | 321 / 483 | 425 / 1,254 |
| range scan p99 (µs) | ‡ | 0.6 | 0.5 | 0.4 | 0.9 | 0.8 | 1.1 |
| peak RSS, memory mode (MiB) | 12.1 | 6.7 | 11.6 | 6.7 | 15.2 | 93.9 | 91.8 |
| buffered WAL write (M records/s) | 5.05 | 9.00 | 9.52 | 10.08 | 7.34 | 4.63 | 3.19 |
| buffered WAL write (MiB/s) | 154 | 275 | 291 | 308 | 224 | 141 | 97 |
| buffered WAL mutation p99 (ns) | ‡ | 1,301 | 1,242 | 297 | 636 | 901 | 1,360 |
| recovery replay (M records/s) | 5.50 | 9.22 | 9.57 | 10.50 | 8.26 | 4.50 | 3.71 |
| group 128 WAL write (k records/s) | unsupported | 183 | 179 | 186 | 178 | 170 | 151 |
| group 128 fdatasyncs/s | unsupported | 1,434 | 1,399 | 1,451 | 1,393 | 1,330 | 1,183 |
| group 128 write + fdatasync p50 / p99 (µs) | unsupported | 618 / 1,164 | 612 / 1,341 | 598 / 1,437 | 635 / 1,270 | 3,322 / 16,656 | 624 / 1,778 |
| peak RSS, buffered WAL (MiB) | 15.1 | 6.1 | 11.4 | 6.0 | 14.6 | 94.6 | 103.2 |

† Zorn's clock advances in 1 ms steps; these phases take less than 1 ms, so most
rounds read 0 (scan: 3 of 10 rounds read one step; full scan: 5 of 10). The
other Zorn phases took 6–33 ms per round and use the mean.
‡ Not measurable with Zorn's 1 ms clock (see [Zorn](#zorn)).

Reading the results:

- Zorn's tree operations run at 52–77 % of C's rate: inserts (which shift keys
  within a node on every call) are furthest behind, lookups closest. Every array
  and arena access in Zorn is checked, and every function entry and loop
  back-edge is a safepoint.
- Zorn's buffered WAL and recovery run at 56–60 % of C. Each 4 KiB page is one
  host import call, like one `write` in C, so the gap is the record encoding
  and tree work, not the I/O path.
- With `fdatasync` every 128 records all six comparison languages are limited by
  the device at about 1,200–1,450 syncs per second. Java's sync latency was
  higher in this run (p50 3.3 ms); an earlier run on the same host showed the
  same spike for C++ instead, so it reflects concurrent host I/O, not the language.
- The JVM and V8 account for most of their ~92–103 MiB peak RSS; the tree itself
  is about 3 MiB (2,115 nodes of 1.5 KiB). Zorn's 12–15 MiB includes the
  `zorn run` CLI and host.

## Limits of the comparison

- The CPU is pinned, not isolated. Other work on the host moves these short,
  memory-bound timings; the report records the load average at the start and end.
- Without `--io-dir` the WAL lives on the container's tmpfs, where `fdatasync`
  costs nothing; only an `--io-dir` run measures a real filesystem and device.
  The report records the filesystem type. The buffered tier measures the page
  cache, not the device.
- Peak RSS includes each runtime (JVM, V8, Go runtime, Zorn host) and the
  latency-sample buffers of the latency round.
- Latencies include two clock reads per operation, whose cost differs by
  language (`clock_gettime` through the vDSO, `System.nanoTime`,
  `process.hrtime.bigint`, a Zorn host import).
