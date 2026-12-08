# In-memory columnar query executor benchmark

This suite compares Zorn (generated C compiled by GCC and Clang), C, C++,
Rust, Go, Zig, Java (OpenJDK HotSpot), Node.js and Python on three columnar
query operators over 1,000,000 and 10,000,000 deterministic typed rows:
predicate filtering into a selection vector, hash group-by aggregation, and an
equi-hash-join against a dimension table. Every column is a typed vector of
`u32`: `Seq<u32>` in Zorn, and the plain typed array of each language
(`array('I')` in Python, `Uint32Array` in Node.js, `int[]` in Java).

From the repository root, choose an available CPU and run:

```sh
bench/docker/run.sh test
bench/docker/run.sh --cpu 5 --pmu -- \
  python3 -IB bench/cross-language/columnar/columnar_bench.py --cpu 5 --counters > columnar-run.json
```

The defaults are 4 rounds, 1 warm-up and 5 timed iterations per process. With
10 million rows a Python process spends about a minute generating its table and
several seconds per query iteration, so the default run takes over an hour.
For a smoke test, add `--sizes 1000 --rounds 1 --iterations 2`; select modes
with e.g. `--modes join`. Without `--counters`, no PMU permission is needed and
the counter fields are `null`; with it, missing or inaccessible hardware
counters fail the run. All compilers and programs, including Zorn, are built
and run in the same pinned container.

## Data contract

The table has `N` fact rows and `M = max(1, N / 8)` dimension rows. All values
come from one xorshift32 generator with state `x = 2463534242`; each draw does
`x ^= x << 13; x ^= x >> 17; x ^= x << 5` modulo 2^32 and returns `x`.

1. Dimension row `j` in `0..M`: `dkey[j] = (j * 0x2545F491) mod 2^31`
   (unique, because the multiplier is odd) and `region[j] = draw % 25`.
2. Then fact row `i` in `0..N` draws six values in this order:
   - `cust = ((draw % (M + M / 4)) * 0x2545F491) mod 2^31`; about 20 % of
     rows reference a key that is absent from the dimension;
   - `grp = (draw % 65536) * 7919 + 1` (sparse group keys, never 0);
   - `quantity = draw % 50 + 1`;
   - `price = draw % 100000 + 100`;
   - `discount = draw % 11`;
   - `date = draw % 2557`.

All products are computed modulo 2^32 before the final reduction; every stored
value is below 2^31, so signed 32-bit columns hold them exactly. The revenue of
row `i` is `price * (100 - discount)`, which is below 2^24.

## Queries

`fold(h, v) = ((h ^ v) * 16777619) mod 2^32`, and `fold(h, a, b, ...)`
applies it left to right from `h = 2166136261`. Each query returns
`(count, total, digest)`; `count` and `total` are exact integers below 2^53,
and `digest` is a sum modulo 2^32.

- **filter**: select the rows with `365 <= date < 1460`, `2 <= discount <= 8`
  and `quantity < 30` into a selection vector of row indices in increasing
  order. Then `count` is its length, `total` the sum of the selected revenues
  and `digest = Σ fold(i, revenue(i))` over the selected rows.
- **aggregate**: group all rows by `grp`, computing `count`, `sum(quantity)`,
  `sum(revenue)` (64-bit), `min(price)` and `max(price)` per group. `count` is
  the number of groups, `total` the sum of all group revenues and
  `digest = Σ fold(key, count, sum_quantity, sum_revenue mod 2^32,
  sum_revenue div 2^32, min_price, max_price)` over the groups.
- **join**: build a hash table on the dimension keys and probe it with every
  fact row's `cust`, producing the matching `(i, j)` pairs in fact-row order
  as two output vectors. `count` is the number of pairs, `total =
  Σ revenue(i) * (region[j] + 1)` and `digest = Σ fold(i, j, region[j])`.

Every port implements the same physical plan, so the comparison measures the
languages rather than different algorithms:

- Output vectors (the selection vector, the group columns, the join pairs) start
  empty in every iteration and grow by appending: `Seq`, `std::vector`, `Vec`,
  Go slices, `array('I')`, or a typed array doubling from 16 entries in C, Zig,
  Java and Node.js.
- Hash tables are open-addressing slot arrays of `u32`, allocated zeroed in
  every iteration, holding `index + 1` (0 is empty). The aggregation table has
  `capacity(min(N, 65536))` slots and the join table `capacity(M)`, where
  `capacity(e)` is the smallest power of two ≥ `2e`. With `bits = log2(capacity)`,
  the home slot of `key` is `((key * 0x9E3779B1) mod 2^32) >> (32 - bits)` (0
  when `bits` is 0), and collisions probe linearly with wrap-around.
- The aggregation appends a new group, in first-seen order, to dense group
  columns (`key`, `count`, `sum_quantity`, `sum_revenue`, `min`, `max`); the
  join inserts dimension rows in order `0..M` and stops probing a fact row at
  the first matching key (keys are unique).
- `count`, `total` and `digest` are computed from those outputs inside the
  timed iteration.

## Process protocol and checks

Each port is invoked as `PROGRAM ROWS MODE WARMUP ITERATIONS`, with `MODE`
0 (filter), 1 (aggregate) or 2 (join). It generates the table once and times
that as `generate_ns`, runs `WARMUP` untimed iterations, then `ITERATIONS`
timed ones, and prints one JSON object:

```json
{"rows": 1000, "mode": "filter", "generate_ns": 123,
 "elapsed_ns": [...], "counts": [...], "totals": [...], "digests": [...]}
```

`oracle.py` independently regenerates the rows and evaluates all three queries
with dictionaries in one pass outside the measured processes. **The runner
compares every iteration's `count`, `total` and `digest` with the oracle**
before it accepts a sample, and rejects wrong iteration counts and
non-positive timings. Unit tests pin the oracle at small sizes,
check it against brute-force definitions and check the rejection paths.

## Interpreting measurements

Each sample launches a fresh process; rounds rotate the ten implementations
forward and backward. An iteration's monotonic wall timer covers allocation of
its hash table and output vectors, the operator, the result computation, and
the release of those buffers when the language releases them on return. Go,
Java and Node.js may reclaim them later; Python releases them by reference
counting. Zorn's timer covers one guarded step of the cell, including its
dispatch and the teardown of the step's local vectors; the columns stay in
the cell state across steps, and generation is a separate step.

The report gives, per implementation, the median and nearest-rank p95 of all
timed iterations pooled over the rounds, `rows_per_second = N / median`, the
median generation time and the maximum peak RSS (`wait4`) across samples.
RSS includes the runtime and the whole table.

With `--counters`, the native launcher counts user-mode branch instructions,
branch misses, cache references and cache misses for the whole process,
including startup, table generation and output. Each round therefore also runs
every implementation once with no iterations, and the report includes
`query_counters_per_iteration`: the median counts of the measured processes
minus the median counts of these generation-only processes, divided by
`ITERATIONS + WARMUP`. This difference is an estimate and can be noisy or even
negative for short queries. Hardware cache events are CPU-specific and do not
correspond to one cache level portably.

Java and Node.js run `WARMUP + ITERATIONS` invocations in one process, so the
first iterations include JIT compilation unless the warm-up absorbs it; the p95
reflects that. The JSON records tool versions, flags, source hashes, bundle
hashes, execution order, CPU and pre/post machine conditions.

A [single-round verification run](../columnar-verification-run.json) with
counters at both production sizes passed every check on one P-core. The host
load average was about 24–26 on 16 CPUs during that run, so its timings show
that the suite works and are not a reference comparison; repeat it on an idle
core with more rounds for stable numbers.
