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
