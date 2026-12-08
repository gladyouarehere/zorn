# Benchmark results

Latest integrated v0.1 measurements with no competing audit jobs: [release results](../tests/verification/README.md#benchmark-without-competing-audit-work) and [raw JSON](v0.1-release-audit.json). The older reference below used a different tree and load.

Reference run of `ZORN=compiler/target/release/zorn bench/run.sh --json` (full mode,
90 s), raw document in [reference-run.json](reference-run.json).

**Machine:** Intel Core Ultra 7 255H (hybrid, 16 cores), Linux 7.2, gcc 16.2.1, clang 23.1.3,
rustc 1.100.1; tree at commit `3f3451e` plus `bench/run.sh` and `bench/report.py`. Steady-state
runs were pinned to one performance core. The machine was not isolated: other agents' builds
ran at the same time (load average about 4), so expect about ±10–30 % noise on single numbers,
most of it on the C references. Checkpoints were written to btrfs (`/var/tmp`).

Every workload, variant and reference reached its specified result before any timing was
interpreted.

## Steady state (ticket item 2)

Microseconds per step (median of 21 samples × 40 steps); ratio = checked ÷ C at `-O2`. The
share columns attribute the overhead over C to one kind of check each (removing only that
check); they need not add up to 100 % because the checks interact.

| Workload | Compiler | Checked µs | C µs | Ratio | Overflow | Bounds + handle | Back-edge poll | Entry check + poll | ≤ 1.5× |
|---|---|---:|---:|---:|---:|---:|---:|---:|---|
| arith | gcc | 774.7 | 536.0 | 1.45 | 83 % | −5 % | 29 % | 0 % | yes |
| arith | clang | 605.9 | 301.7 | 2.01 | 60 % | −3 % | −12 % | −2 % | **no** |
| particles | gcc | 782.4 | 274.1 | 2.85 | 1 % | 52 % | 9 % | 2 % | **no** |
| particles | clang | 881.5 | 156.6 | 5.63 | −1 % | 56 % | 18 % | 2 % | **no** |
| calls | gcc | 314.2 | 77.8 | 4.04 | 11 % | 1 % | 2 % | 4 % | **no** |
| calls | clang | 461.6 | 153.7 | 3.00 | 58 % | 0 % | 0 % | 50 % | **no** |
| arrays | gcc | 362.5 | 300.3 | 1.21 | 73 % | 8 % | 16 % | 9 % | yes |
| arrays | clang | 548.8 | 455.7 | 1.20 | 85 % | 8 % | 6 % | 8 % | yes |
| matrix | gcc | 377.2 | 144.8 | 2.60 | −3 % | −4 % | 99 % | −8 % | **no** |
| matrix | clang | 424.3 | 216.3 | 1.96 | −1 % | −3 % | 101 % | 1 % | **no** |

With every check removed (`unchecked`), all workloads except `particles` (1.6–2.6×, which
also pays for `Option` handles and slot address computation) run within 6 % of C.

### Particles after arena slot reuse (tk-06326c)

Checked time divided by the C reference time at `-O2` (lower is better):

| Compiler | Original full sample | After: `bench/run.sh --quick` | After: full particles sample |
|---|---:|---:|---:|
| gcc 16.2.1 | 2.85× | 1.10× | 1.11× |
| clang 23.1.3 | 5.63× | 2.78× | 2.70× |

Both post-change runs used CPU 5. The particles-only full sample interleaved the checked
binary and C reference for 3 rounds of 7 samples × 40 steps; validation and final checksums
matched on both compilers. GCC meets the 1.5× budget; Clang still exceeds it. These are
ratios to C within each run, not wall-clock speedups between runs.

### Clang particle handles versus storage (tk-581455)

Particles-only probe of `50fa602`: Clang 23.1.3, `-O2 -ffp-contract=off`, same `bench_host`
and Core Ultra 7 255H P-core (CPU 5, AC). Six rotating rounds of five samples × 12 steps,
three warm-up steps per run. Shared machine (one-minute load 14.12); these are paired
diagnostic measurements, not a reference budget verdict.

| Variant | Median µs/step | p95 µs/step | Median ÷ public C |
|---|---:|---:|---:|
| Public dense C, unchanged (40 B/particle, `int32_t` index) | 196.18 | 207.20 | 1.00× |
| Dense C with ABI 1 `Option<Handle>` layout (48 B/particle) | 193.33 | 195.24 | 0.99× |
| C with arena storage, no partner check | 287.12 | 310.69 | 1.46× |
| C with arena storage and partner check | 286.08 | 293.15 | 1.46× |
| Generated cell, no partner check | 241.91 | 247.34 | 1.23× |
| Generated cell, checked | 270.02 | 277.58 | 1.38× |

The private C controls use the public reference's physics and update order unchanged.
First replace the sentinel index with a one-byte tag and `{u32 index, u32 gen}` at
payload offset 4. Then use a `zorn_arena_t` with stride 48, a separate `u32` generation
table and a loop over the captured `high` that skips even generations. The checked
C control adds `zorn_arena_live` before the partner's `zorn_arena_slot`; every slot starts
occupied with generation 1 in every variant. The private generated control removes
only the `zorn_arena_live` guard in its copy of `zorn_arena_at`; in `step` the current slot
is already established by iteration and only the partner calls `zorn_arena_at`. The
option-tag check, integer checks and safepoints remain. Every run matched the
independently specified step-3 checksum (`378888.96088156773`) and the public
reference's step-66 checksum (`347487.45539700065`).

The wider option layout alone shows no slowdown in the dense C loop. Dynamic arena
addressing and occupancy scanning together cost about 94 µs in the C controls even
without partner validation. Removing the partner guard from the generated cell saves
28 µs by pooled medians; the checked cell was slower in every round. The same guard
does not show a measurable marginal cost in the hand-written arena loop. These
deltas are not additive across loop shapes: the C control does not reproduce the
generated option dispatch, strip-mining or guard. The generated cell still costs
about 46 µs above public C with its partner check removed. A dense reference assumes
away the occupancy and handle semantics, and this probe does not justify changing
the compiler, ABI, or stale-handle behavior.

### After strip-mining counted-loop polls (tk-6d7506)

Counted loops now poll once per chunk of at most 4096 iterations, and a range with literal
bounds and at most 4096 iterations polls once before it starts (DESIGN.md §7.4, A35). The
same steady-state cells built from the tree before (`base`) and after (`new`) the change, run
alternately with the same `bench_host` on one CPU, 5 rounds of 5 samples × 100 steps,
median µs per step. The C reference ran in the same session; the machine was loaded, so
compare `new ÷ base` rather than single numbers. Both trees predate tk-06326c below, so the
`particles` rows show the earlier arena code.

| Workload | Compiler | base µs | new µs | new ÷ base | C µs | new ÷ C |
|---|---|---:|---:|---:|---:|---:|
| arith | gcc | 1191.1 | 1073.3 | 0.90 | 806.1 | 1.33 |
| arith | clang | 783.4 | 808.0 | 1.03 | 351.8 | 2.30 |
| particles | gcc | 1072.0 | 1030.0 | 0.96 | 369.6 | 2.79 |
| particles | clang | 1111.3 | 1117.0 | 1.01 | 197.7 | 5.65 |
| calls | gcc | 418.0 | 418.1 | 1.00 | 106.8 | 3.91 |
| calls | clang | 610.7 | 599.1 | 0.98 | 201.8 | 2.97 |
| arrays | gcc | 488.9 | 467.1 | 0.96 | 362.6 | 1.29 |
| arrays | clang | 715.6 | 715.5 | 1.00 | 602.5 | 1.19 |
| matrix | gcc | 456.2 | 275.9 | **0.60** | 202.2 | **1.36** |
| matrix | clang | 502.0 | 257.2 | **0.51** | 283.7 | **0.91** |

`matrix` is now within its 1.5× budget with both compilers; no other workload changed beyond
the noise. A first version chunked every counted loop with K = 1024: `matrix` improved the
same way, but `arrays` with gcc became 1.6× slower. Its inner loop (`1..4096`, a dependency
through `a[i - 1]` in memory) then ran as a nested chunk loop, gcc addressed the store and the
next load with different index expressions, and the core no longer forwarded the stored value
without the store-to-load latency. A plain loop for short constant ranges and K = 4096 keep
the old shape for that loop.

## Guard cost (item 3)

The goal is ≤ 50 ns median thread CPU time per empty guarded call on AC under the
[reference protocol](steady/NOTES.md#guard-cost), separately per compiler. It is not a
wall-latency guarantee. The [integrated AC run](../tests/verification/README.md#benchmark-without-competing-audit-work) missed the target with both compilers. The historical same-machine run below is **unscored**: AC was offline.

Guard-only run of `4f386f6` with tk-a395a0: ABI 1, x86-64 Linux 7.2.15-4-omarchy,
Core Ultra 7 255H P-core CPU 5, `intel_pstate` / `powersave` / `performance` EPP,
one-minute load 23.91. Checked cell and uninstrumented host, both `-O2`; one warm-up
and nine measured batches of 1,000,000 calls. Timings are ns/call.

| Compiler | CPU median / p95 | CPU min–max | Wall median / p95 | Wall min–max | Median user cycles/call | Effective GHz estimate (median) |
|---|---:|---:|---:|---:|---:|---:|
| gcc 16.2.1 | 92.844 / 92.923 | 92.739–92.923 | 93.337 / 93.753 | 93.260–93.753 | 203.27 | 2.19 |
| clang 23.1.3 | 83.653 / 91.328 | 71.654–91.328 | 84.074 / 91.776 | 71.956–91.776 | 200.22 | 2.39 |

PMU running time equaled enabled time in every batch. The older projections below were
estimates, not measurements at maximum clock. Neither those verdicts nor the historical
runs under different load are comparable reference results.

Full `bench/run.sh --json` (9 × 1,000,000 calls, CPU 5, commit `22fddaf` plus tk-8c305e,
load average about 10 from other agents):

| Compiler | Estimated cycles per call | Projected ns at 5.1 GHz | Measured CPU ns and endpoint frequency | Retired projection verdict |
|---|---:|---:|---:|---|
| gcc 16.2.1 | 204 | 40.0 | 113.3 at 1.8 GHz | yes |
| clang 23.1.3 | 201 | 39.5 | 111.8 at 1.8 GHz | yes |

History in measured ns per call; the earlier runs reported only wall time at an unknown clock:

| Compiler | Reference run | After tk-a6740c: quick run | After tk-a6740c: guard-only full sample | v0.1 audit full run |
|---|---:|---:|---:|---:|
| gcc 16.2.1 | 95.1 | 53.8 | 41.5 | 68.1 |
| clang 23.1.3 | 88.7 | 51.9 | 41.2 | 65.1 |

These wall-time runs cannot establish the CPU-time goal or isolate a clock effect.
The guard reads
`CLOCK_MONOTONIC` twice: on entry, which also refreshes the platform clock, and on exit for
`elapsed_ns`. It also publishes the entry sample, sets the jump target, runs the checked
step, and synchronizes with interrupt delivery on exit. Reusing the previous exit as the next
entry would incorrectly charge idle time to `inspect` step timings.

## Entry and overflow checks (tk-c3bac3)

`zorn_rt.h` changed in three ways; the generated code, the ABI and trap behavior did not:

1. **Multiplication by a constant** compares the other operand against constant bounds
   (`a > MAX / c`, folded at compile time) and then forms the plain product. Previously
   `__builtin_mul_overflow` produced a widening `mul` with the overflow flag on the
   loop-carried dependency chain. The general path is unchanged, and
   `runtime/tests/test_mul.c` checks the new test exhaustively for 8-bit operands and against
   an exact 128-bit reference for wider ones.
2. **Cold trap path and unlikely tests.** The call into `api->trap` is made from a small
   out-of-line helper marked `cold` (`zorn_trap_slow`). The poll, stack and add/sub/mul
   overflow tests are marked unlikely. Before, clang placed the entry poll and stack check on
   taken branches: three taken jumps per call of `fib`. A second cold helper for the
   safepoint call gained nothing anywhere and cost gcc 9 % on `particles`, so the poll calls
   `api->safepoint` inline.
3. **Measured and rejected: folding the entry poll into the stack-limit comparison**
   (DESIGN.md §7.4). Deleting the entry poll entirely, which bounds what folding could gain,
   removes 13 % of the instructions of `calls` but only 1 % of its cycles with both
   compilers. That does not justify changing the ABI meaning of `stack_limit`.

Was gcc's `calls` gap caused by `zorn_trap` being an indirect call through `ctx->api`? No.
With every trap and poll replaced by `__builtin_trap()`, gcc still runs at 3.7× of C. GCC
eliminates `depth` recursion and turns one branch of `fib` into a loop in the C reference.
Changing the trap target alone does not recover those optimizations.

Because the load on the shared machine made wall-clock samples swing by up to 2×, the
comparison counts user-mode cycles with `perf_event_open` on one performance core, for the
same `generated.c` compiled once against the previous header and once against the new
one. Each configuration ran 3 times, interleaved; the medians are below, and the spread
between runs is under 1 %. Megacycles per step, ratio to the C reference in parentheses:

| Workload | Compiler | Before | After | C |
|---|---|---:|---:|---:|
| calls | gcc | 1.077 (3.88×) | 1.042 (3.76×) | 0.277 |
| calls | clang | 1.695 (2.91×) | 1.045 (1.80×) | 0.582 |
| arith | gcc | 2.864 (1.31×) | 2.292 (1.05×) | 2.186 |
| arith | clang | 2.726 (2.16×) | 2.163 (1.72×) | 1.260 |
| particles | gcc | 0.929 (0.98×) | 0.919 (0.97×) | 0.950 |
| particles | clang | 1.211 (2.24×) | 0.846 (1.56×) | 0.541 |
| matrix | gcc | 0.875 (1.56×) | 0.865 (1.54×) | 0.560 |
| matrix | clang | 0.816 (1.00×) | 0.813 (0.99×) | 0.818 |
| arrays | gcc | 1.576 (1.15×) | 1.575 (1.15×) | 1.372 |
| arrays | clang | 2.552 (1.18×) | 2.553 (1.18×) | 2.158 |

The generated code is that of the tree after tk-06326c (arena and bounds check elision) and
tk-6d7506 (strip-mined back-edge polls), so `particles` and `matrix` start lower than in the
reference run. `calls` and `arith` improve with both compilers, and no workload gets slower.
`arith` with gcc is now within 5 % of C. With clang it still misses the 1.5× budget: the
checked additions on its dependency chain remain. `calls` with clang drops from 2.91× to
1.80×. `calls` with gcc improves only 3 %, for the reason above. `particles` with clang drops
from 2.24× to 1.56×.

Two configurations were dropped because they made gcc slower somewhere. An inline trap path
that is not cold takes gcc's `calls` back to 3.88× and costs 2 % on `particles`, for 2 % on
`arith`. A cold safepoint helper costs gcc 9 % on `particles` (see 2).

### Recursive calls: accepted v0.1 exception (tk-766da5)

`calls` misses the nonbinding 1.5× target on both toolchains. The v0.1 audit at `f4a3ccd`
measured 3.79× with GCC and 1.80× with Clang. A scoped rerun at `e82869e` used the unchanged
`fib(25)` and `depth(2000)` workload, the shipped `-O2` flags and the same benchmark host
per compiler. Configurations were interleaved for 3 rounds of 5 samples × 10 steps,
pinned to CPU 5 of the Core Ultra 7 255H (shared machine, one-minute load 8.85).
Every variant and C reference produced checksum `77025` before and after timing.

| Compiler | Checked µs | No add/sub/mul traps µs | No entry checks µs | Unchecked µs | C µs | Checked ÷ C |
|---|---:|---:|---:|---:|---:|---:|
| gcc 16.2.1 | 439.3 | 339.7 | 432.6 | 117.4 | 117.9 | 3.73× |
| clang 23.1.3 | 444.5 | 347.6 | 483.5 | 267.0 | 266.1 | 1.67× |

Disassembly shows two recursive call sites in `fib` and one in `depth` on both toolchains
with checks enabled or with only entry checks removed. Removing the arithmetic traps
eliminates `depth` recursion and reduces `fib` to one recursive call site, as in C, but
still leaves entry checks. Removing both check families nearly matches C. The controls
therefore change both the executed checks and the recursion shape; their costs are not
additive.

Accept the miss for this workload on these v0.1 backends. Keep the 1.5× target and report
the miss, rather than weakening synchronous overflow, stack checks or entry safepoints.
Neither the benchmark input nor the shipped runtime or compiler changes.

### Unsigned addition in `arith` (tk-3c9d49)

The unsigned-add helper checks `a > MAX - b` independently of the result, so Clang
can narrow the masked sum without losing the overflow trap. On CPU 5, with the
same generated C and interleaved runs, checked `arith` took 1.425× Clang C and
1.037× GCC C (original comparison: `0fa5cb8`). These are measurements of that
workload, not a general speed guarantee.

## Patch latency (item 4)

Real `zorn-host`, 30 runs per row, `probation_ticks: 1`, `snapshot: full`, no store.
Milliseconds, median / p95.

| Kind | State | Verify | C generation | C compile | Submit-to-commit | Total | Submit ≤ 5 ms |
|---|---|---:|---:|---:|---:|---:|---|
| code-only | 1 KiB | 0.69 / 1.42 | 1.39 / 3.52 | 79.1 / 85.5 | 0.44 / 0.97 | 82.1 / 87.7 | yes |
| code-only | 1 MiB | 0.69 / 0.81 | 1.36 / 1.55 | 77.5 / 81.0 | 1.12 / 1.84 | 80.8 / 84.8 | yes |
| code-only | 100 MiB | 0.70 / 0.83 | 1.37 / 1.48 | 78.4 / 81.7 | 52.5 / 68.2 | 132.9 / 151.0 | **no** |
| migrating | 1 KiB | 0.75 / 0.86 | 1.45 / 1.63 | 88.6 / 91.7 | 0.39 / 0.99 | 91.3 / 94.3 | – |
| migrating | 1 MiB | 0.75 / 0.95 | 1.41 / 1.69 | 89.8 / 95.4 | 1.40 / 1.91 | 93.6 / 99.6 | – |
| migrating | 100 MiB | 0.77 / 0.86 | 1.40 / 1.49 | 88.4 / 92.2 | 47.4 / 59.1 | 138.6 / 150.3 | – |

This historical run scored every code-only row. The budget now covers states up to 1 MiB;
see [the 100 MiB scope](#100-mib-full-snapshots-scope-of-the-submit-budget).

## Pause across a patch (item 5)

Host ticking every 16 ms; longest gap between two ticks across the patch, worst of 5 repeats;
pause = gap − 16 ms.

| Case | 1 KiB gap / pause | 1 MiB gap / pause | 100 MiB gap / pause |
|---|---:|---:|---:|
| code-only, `snapshot: full`, 0 probation ticks | 16.20 / 0.20 | 16.29 / 0.29 | 74.2 / 58.2 |
| code-only, `snapshot: none`, 0 probation ticks | 16.32 / 0.32 | 16.17 / 0.17 | 16.26 / 0.26 |
| code-only, default (`full`, 1 probation tick) | 16.44 / 0.44 | 16.32 / 0.32 | 65.3 / 49.3 |
| migrating, 0 probation ticks | 16.28 / 0.28 | 16.30 / 0.30 | 60.4 / 44.4 |
| migrating, 1 probation tick | 16.29 / 0.29 | 16.59 / 0.59 | 54.3 / 38.3 |

Budget (≤ one tick period up to 1 MiB): met in every case.

### 100 MiB full snapshots after `tk-85eba6`

The arena still reserves 4,194,304 slots, but copies only the first 3,276,800 slots and
generations: 112.5 MiB instead of 144 MiB. This includes freed and retired slots below
the high-water mark, so handle generations and free-list order survive rollback.

The full `bench/run.sh --json` rerun on the reference machine measured **57.2 ms** median
submit-to-commit (p95 86.7 ms); worst excess pause was 51.2 ms without probation and
58.8 ms with one probation tick. This run alone does not beat the historical submit time.

To compare under the current load, the same 100 MiB `patch_latency` and `pause` cases
ran on CPU 5 in before/after/after/before order against hosts built from `79ec382`
without and with the copy change. Each column is a separate batch, in milliseconds.

| Metric | Before 1 | After 1 | After 2 | Before 2 |
|---|---:|---:|---:|---:|
| Submit-to-commit, median of 10, one probation tick | 361.8 | 175.7 | 130.0 | 236.0 |
| Excess pause, worst of 5, no probation | 464.6 | 203.3 | 176.6 | 200.9 |
| Excess pause, worst of 5, one probation tick | 137.6 | 223.7 | 157.5 | 209.7 |

Both post-change submit medians improved. Worst tick pauses were noisy, with no
consistent improvement during probation. The 5 ms submit budget is still missed.

### 100 MiB full snapshots: scope of the submit budget

Ticket tk-018b53. The code-only submit budget (≤ 5 ms, C compiler excluded) now applies to
states up to 1 MiB, like the pause budget. Larger rows report measurements and sizes only.
The runtime is unchanged: every size still takes a full snapshot and runs its probation tick,
and the benchmark still checks tick, generation and element values after every patch.

**Measurements.** `zorn-bench-latency --runs 30` (the patch-latency part of `bench/run.sh`),
release CLI, host pinned to CPU 5 (`taskset -c 5`), Intel Core Ultra 7 255H, gcc 16.2.1, no
store. These are **not** reference conditions: builds and tests of other agents ran at the
same time. Run A had a load average of 5–10 on 16 CPUs. Run B ran a few minutes earlier,
at a load average of about 7 but with only about 2.4 GB of free memory, right after a period
of load averages up to 25. The ticket's reference run at `f4a3ccd`,
on an unloaded machine, is listed for comparison. Submit-to-commit in milliseconds, median /
p95, 30 runs:

| State | Run A | Run B | Reference `f4a3ccd` | Budget |
|---|---:|---:|---:|---|
| 1 KiB | 0.114 / 0.143 | 0.121 / 0.136 | – | met |
| 1 MiB | 0.577 / 0.625 | 0.600 / 0.648 | – | met |
| 100 MiB | 16.9 / 36.1 | 60.2 / 62.9 | 16.6 / 21.3 | not scored |

Sizes of the newest code-only snapshot, in bytes (identical in both runs):

| State | Elements (payload) | Copied by the clone | Charged, live domain | Charged, snapshot domain |
|---|---:|---:|---:|---:|
| 1 KiB | 1,024 | 1,216 | 1,216 | 1,216 |
| 1 MiB | 1,048,576 | 1,179,712 | 1,179,712 | 1,179,712 |
| 100 MiB | 104,857,600 | 117,964,864 | 150,995,008 | 150,995,008 |

The copy is the 64-byte root block plus 36 bytes per slot below the high-water mark: 32 for
the element and 4 for its generation. The charge also covers the spare capacity of the
arena. At 100 MiB that is 4,194,304 slots against 3,276,800 used, reserved in fresh zero
pages and never touched.

**Where the time goes.** In a temporary build with timers in `host.c` (not committed), the
30 code-only rows at 100 MiB, measured at a load average of 8–12, took 25.8 / 33.2 ms
(median / p95) in the host's `patch` handler. The client measured 25.8 / 33.2 ms for the
same rows. The clone took 23.9 / 32.7 ms of this, freeing the evicted snapshot 0.78 / 2.73 ms,
and the rest of the patch 0.12 ms (median): loading, gates, the probation step and the
commit.

A microbenchmark of the real `domain.c` and `arena.c`, run on CPU 5 at a load average of
about 5, cloned the same 3,276,800-element arena. Medians of 10 runs:

| Step | Time |
|---|---:|
| `zorn_arena_clone_in` into a fresh domain | 13.2 ms |
| first touch of the copied range in a fresh mapping (one byte per page) | 6.4 ms |
| `memcpy` of the 117,964,800 copied bytes into pages already touched | 5.6 ms |
| destroying the clone's domain | 0.3 ms |

So the clone splits about evenly into page faults on fresh memory and the copy. **The copy
alone exceeds 5 ms**, even into pages that are already faulted in. Under memory pressure the
faults grow: the same microbenchmark measured 30–37 ms for the clone while Run B's
conditions lasted. This fits Run B's 60 ms.

**Why the target is scoped rather than met.** Any snapshot that copies the state before the
reply must move at least the copied bytes, so it cannot reach 5 ms at 100 MiB on this CPU.
These alternatives were considered and rejected:

- `snapshot: none` or skipping probation would change the semantics of §7.3. Both remain
  explicit requests, and the `code_only_none_p0` pause row shows their cost (≈ 0.1–0.3 ms).
- Reusing the evicted snapshot's memory for the next clone does not work: which snapshot is
  evicted is decided only at commit. A failed trial must keep the old snapshot (§7.3, §7.6),
  so its memory cannot become the new clone. A spare buffer held back for the next clone
  would be an extra state-sized allocation outside `--snapshots N`, which bounds snapshot
  memory.
- Copy-on-write snapshots need `fork`, Linux memory remapping, or `mprotect` and fault
  handlers to track writes. The runtime is portable C17 + POSIX, and correctness must never
  depend on a hardware fault or a signal (invariants 3 and 7). A software write barrier in
  generated code would change the ABI and needs a design amendment.
- A multi-threaded copy cannot help under the reference conditions, which pin the host to
  one CPU, and it would add threads to the commit path.
- `madvise(MADV_HUGEPAGE)` on large domain blocks (Linux only, in a scratch copy of
  `domain.c`) cut the clone domain's destruction from 2.4–2.8 ms to 0.3 ms under load. The
  clone itself stayed noisy at 24–27 ms median. Not adopted.
- Destroying the evicted snapshot after the reply would save about 0.8 ms (median) of
  submit-to-commit. It does not shorten the pause and leaves more than 12 ms. Not pursued.

The budget validator (`bench/report.py`) and `zorn-bench-latency` therefore score the code-only
budget only for the 1 KiB and 1 MiB rows.

## Snapshot, eval, checkpoint (item 6)

| State | Clone (median) | Clone memory | Checkpoint bytes | Checkpoint write | Restore | Fresh start |
|---|---:|---:|---:|---:|---:|---:|
| 1 KiB | 0.002 ms | 1.2 KB | 1.4 KB | 2.2 ms | 2.5 ms | 2.0 ms |
| 1 MiB | 0.40 ms | 1.18 MB | 1.18 MB | 8.9 ms | 8.4 ms | 2.8 ms |
| 100 MiB | 47.5 ms | 151 MB | 118 MB | 492 ms | 569 ms | 74 ms |

`eval` round trip: 0.32 ms median (p95 0.99) host-only with a prebuilt unit; 67 ms median
(p95 70) through the CLI, which compiles the unit with `cc` every time.

## Reading

- **The C compiler is the patch path.** Of an 80–90 ms patch, `cc -O2` with stack
  qualification takes 77–90 ms; verification (0.7 ms), C generation (1.4 ms) and the host's
  submit-to-commit (0.4–1.4 ms up to 1 MiB) together take under 4 ms. The same holds for
  `eval` (67 ms through the CLI against 0.3 ms in the host). These measurements motivate
  evaluating alternative compilation paths. They do not measure a cache hit rate on fresh
  edits; the [object-cache sketch](../.tickets/tk-0355a2.md) is not scheduled for v0.2.
- **The host side of a swap is cheap up to 1 MiB** and well within both budgets: submit-to-
  commit ≤ 1.4 ms, and a patch that arrives between two 16 ms ticks delays no tick by more
  than 0.6 ms. The host serves requests in the idle part of a tick period, so the observed
  pause depends on when the request arrives; its worst case is about one submit-to-commit plus
  one step.
- **Large states pay for the snapshot, not the swap.** At 100 MiB the code-only patch spends
  52 ms cloning the state (`snapshot: none` pauses 0.26 ms), and the migration converts every
  element (47 ms). Checkpoints of 118 MB take about 0.5 s to write and 0.6 s to restore.
- **Steady state misses its budget on 3 of 5 workloads**, each for one identifiable reason:
  back-edge polls in tight counted loops (`matrix`, ~100 % of its overhead; fixed by
  tk-6d7506, now 0.9–1.4×, see above), arena generation
  checks on every element access (`particles`, ~55 %), and entry checks plus overflow checks in
  call-heavy recursive code (`calls`). Integer-heavy straight loops (`arith` with gcc,
  `arrays`) are within 1.21–1.45× in this run. Removing checks can bring generated code
  close to C for these inputs; the Clang `particles` comparison above is a counterexample
  to the claim that lowering itself always costs nothing.
- **Guard timing** uses two clock reads instead of three (tk-a6740c). See the measured
  thread CPU times and their reference conditions above.

## Follow-up tickets (exceeded budgets)

| Budget missed | Ticket |
|---|---|
| `matrix` 1.96–2.60× (back-edge safepoints) | tk-6d7506 — strip-mine back-edge polls in counted loops (done: 0.91–1.36×) |
| `particles` 2.85–5.63× (generation and bounds checks) | tk-06326c — elide repeated arena generation checks, hoist bounds checks |
| `calls` 3.00–4.04×, `arith` with clang 2.01× (entry checks, overflow checks) | tk-c3bac3 — cheaper entry checks and overflow checks (done; see *Entry and overflow checks*) |
| code-only submit-to-commit 52 ms at 100 MiB | tk-85eba6 — cheaper full-snapshot clone; tk-018b53 — budget scoped to states up to 1 MiB (the copy alone exceeds 5 ms at 100 MiB) |

The pause budget was met for every case up to 1 MiB.
