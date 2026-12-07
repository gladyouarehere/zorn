# Steady-state overhead, guard cost and snapshot clone (`bench/steady`)

```sh
python3 -I bench/steady/steady.py [--quick] [--agentlang PATH]
```

The script builds everything under `${BENCH_BUILD:-<repo>/build/bench}/steady`, validates
every binary, then prints one JSON object on stdout (keys `steady_state`, `guard`,
`snapshot_clone`). Progress goes to stderr. It exits non-zero on any build, run or
validation error. Timings never cause a failure: the budgets (steady state at most 1.5x the C
reference, guard cost at most 50 ns) are targets, reported as `within_budget`.
`--quick` uses fewer steps and samples and only the 1 KiB and 1 MiB states. It still covers
every workload, both compilers and all variants. A quick run takes about 4 s and a full run
about 30 s on a 16-core laptop.

The `agentlang` binary is taken from `--agentlang`, then `$AGENTLANG`, then
`compiler/target/{release,debug}/agentlang`, then `PATH`. gcc and clang are used when they are
installed; at least one is required. Timed runs are pinned to one CPU: `$BENCH_CPU`, or else
the highest-numbered CPU with the highest maximum frequency (a performance core on hybrid
machines), so that runs do not migrate between fast and slow cores. The machine is not
otherwise isolated, so expect a few percent of noise. On a loaded machine expect more.

## Workloads (`bench/programs`, C references in `bench/ref`)

| Workload | What `step` does | What it stresses |
|---|---|---|
| `arith` | 400 000 iterations of an LCG (`x = x * 2654435761 + i & 0xffffffff`) folded into an accumulator with shifts | checked `add`/`mul`, shifts |
| `particles` | 24 sub-steps over 4096 particles in an `Arena<P>`: pull towards a partner particle (an `Option<Handle<P>>` in the element), gravity, damping, bounce in a box, f64 math | arena places: a generation check on every `a[h]` access |
| `calls` | `fib(25)` (about 243 000 calls) plus one 2000-deep recursion chain | function-entry stack check and poll |
| `arrays` | 48 passes over a `[u64; 4096]` in the state, with a data-dependent read index (`a[a[i-1] & 4095]`) and a write per element | bounds checks |
| `matrix` | a 64x64 f64 matrix product, computed 3 times | safepoint polls on the back-edges of nested counted loops |
| `empty` | nothing | the fixed cost of a guarded tick |

One step takes roughly 0.15 to 0.8 ms. Each reference `bench/ref/<name>.c` does the same work
in the same order with plain C arithmetic and the same flags apart from the cell-only ones
(`-std=c17 -O2 -fno-strict-aliasing -ffp-contract=off`). It is a separate shared object
loaded with `dlopen`. Its step is called through a function pointer on state that the
compiler cannot see, so nothing can be constant-folded or deleted. Particles use an `int32_t`
partner index with a `>= 0` test where the cell has `Option<Handle<P>>`.

## Harness (`bench/harness/bench_host.c`)

The harness is adapted from the codegen test `mini_host.c`. It loads a cell `.so`, implements
`al_host_api_t` with the runtime's guard and allocation domain, and resolves imports granting
exactly the declared capabilities. Everything runs on a cell thread with a fixed stack
mapping (`al_host_run_cell_thread`). It runs `init` and the invariants under `al_guard_run`.
Then it runs exactly 3 validation steps and reads the state field `checksum` through the
reflection tables: that is the reported `result`. After W warm-up steps it times K samples of
N steps with `CLOCK_MONOTONIC`. Every cell step goes through `al_guard_run` with no deadline,
like the host's hot path. A reference step is a direct call through the function pointer. The
guard costs well under 0.1 us per step, so its share of a step of at least 150 us is negligible.

Samples of the seven configurations of a workload and compiler (6 variants + C reference) run
in interleaved rounds (full: 3 rounds x 7 samples x 40 steps; quick: 1 x 5 x 10). Slow drift
therefore affects all configurations alike. `ns_per_step` values are medians over all
samples.

## Validation (before any timing is interpreted)

`steady.py` holds the specified result of every workload: the `checksum` after `init` and
exactly 3 steps. It was computed independently with a Python model of each workload. Integer
arithmetic is exact. The f64 operations run in the same order, in IEEE-754 binary64, with no
contraction, so the f64 results are reproducible bit for bit. Every cell variant and every C
reference, with each compiler, must reproduce it. The value of `checksum` after all the timed
steps must also equal the reference's. (Every run executes the same total number of steps,
and for `particles` and `arrays` the state evolves.) The checks compare these two endpoints,
not every intermediate state. Any mismatch is an error and the exit status is non-zero.

## Variants: attributing the overhead

The script recompiles each bundle's `generated.c` in a private directory with the shipped
flags of DESIGN.md §6. It uses a private copy of the bundle's `agentlang_rt.h` next to it, and
`#include "agentlang_rt.h"` finds that copy first. `runtime/include/agentlang_rt.h` and the
shipped code are never changed, and each private copy starts with a banner that says so.
Every textual replacement must match exactly once, so a change to the header or the generator
fails loudly. It never silently measures the wrong thing.

- `no_overflow` (header): the checked `add`/`sub`/`mul` helpers keep the arithmetic
  result and drop the trap branch. Unsigned addition and multiplication by a constant
  use the plain result; the other cases use the `__builtin_*_overflow` result.
  Division, negation, shift-range and cast checks stay. They are rare in these
  workloads and mostly constant-folded.
- `no_bounds` (header): `al_index` returns `i` and `al_arena_at` skips the generation check.
  This removes **bounds and handle checks** together.
- `no_backedge_safepoint` (generated.c): deletes the `al_safepoint` line that starts every
  `for (;;) {` loop body.
- `no_entry_check` (generated.c): deletes every function-entry pair: the
  `al_stack_check(ctx, N);` line and the `al_safepoint(ctx, N);` line after it (the stack
  check and the entry poll).
- `unchecked`: all of the above.

Rather than the `#define al_stack_check(...) if (0)` trick, the generated-code edits delete
lines. Before any edit, each `al_safepoint` line in `generated.c` is classified as an entry
poll (it directly follows an `al_stack_check` line) or a loop poll, attributed as `backedge`:
it directly follows `for (;;) {` (an ordinary `while` back-edge or the chunk loop of a
strip-mined counted loop, including a recognized monotone `while`) or directly precedes it
(a counted loop with a short constant trip count, DESIGN.md §7.4). A counted loop header that
carries its increment, `for (; i < h; i = ...) {`, is classified the same way as `for (;;) {`.
The only `for (;;) {` without a poll is the inner loop of a chunk, right after its
`al_strip_end_` line, or a short loop marked as sharing its function-entry poll. Shared polls are
attributed to entry: deleting the entry check removes both roles, while the back-edge-only variant
leaves the shared entry poll intact. Small literal array repeats built directly have a marked chunk
poll attributed to back-edge. If any poll, loop or stack check fits none of these shapes, the run fails.

`overhead_share.X = (checked - variant_without_X) / (checked - c_reference)` and
`unattributed = 1 - sum`. The checks are not independent: a check that blocks an optimisation
on its own may cost nothing once another check blocks the same optimisation, and the reverse.
`calls` is the clearest case. With both compilers, `unchecked` matches C: without any check
the compiler transforms the recursion as it does in plain C, and the object code has as few
call sites as the reference (5 instead of 26 for gcc). With gcc, removing any single kind
of check recovers little. With clang, removing the overflow checks or the entry checks each
recovers about half. So the shares need not add up to 1, and noise can make a
share negative or larger than 1. The values are reported as measured.

## Guard cost

`ns_per_call` measures one `al_guard_run` of the `empty` cell's step: the guard's
arm and disarm, the dispatch stack check, the wrapper's entry check and poll. As in the host,
`al_guard_run` reads `CLOCK_MONOTONIC` twice: on entry, which also refreshes the platform
clock, and on exit for `elapsed_ns`. These two clock reads are a large part of the cost. The
harness and runtime are built with the same compiler as the cell (`-O2`).

One unscored batch warms the same guard and empty step. Each subsequent batch (full:
9 × 1,000,000 calls; quick: 5 × 200,000) is timed with `CLOCK_THREAD_CPUTIME_ID` and
`CLOCK_MONOTONIC`. Both report median, nearest-rank p95, minimum and maximum ns/call.
Wall time includes time waiting to run. The goal is CPU cost, not scheduler latency:
only the median **measured thread CPU time** is compared to 50 ns, separately per compiler.

The reference is ABI 1, x86-64 Linux, Core Ultra 7 255H P-core CPU 5, on AC with
`intel_pstate`, `powersave` governor, `performance` EPP, no own competing workloads;
gcc 16.2.x or clang 23.1.x (the exact patch version is recorded in the JSON), shipped checked
`-O2` cell and uninstrumented `-O2` host, normal dispatch and poll, no deadline.
For a full run under these conditions only, set
`BENCH_CPU=5 BENCH_GUARD_REFERENCE=1`. This confirms the setup (including load and any
unreadable policy attributes); detected contradictions disqualify the run. Quick,
unconfirmed and other non-reference runs have `within_budget: null`, not pass or fail.
This is neither a release gate nor a DESIGN timing promise.

`user_cycles` records per-batch Linux PMU user-core cycles, enabled ns and running ns
(null if unavailable). `effective_mhz_estimate` divides cycles scaled by enabled/running
by thread CPU time over the batch: an interval estimate, not the instantaneous clock.
`endpoint_khz` is a separate `scaling_cur_freq` reading *after* each batch (0 if unknown).
Neither telemetry source affects the verdict; no maximum-clock time is projected.

## Snapshot clone

`bench/programs/state.al.tmpl` is instantiated with `N` = 32, 32768 and 3276800 elements of
32 bytes (nominal 1 KiB, 1 MiB, 100 MiB). The harness runs `init` and then, for every run,
creates a fresh allocation domain, allocates the root state in it, and times
`al_reflect_clone` alone. Domain creation and destruction are not timed. Page faults on the
new buffers are included, because they are part of a real clone. `clone_bytes` is
`al_domain_bytes` of the clone domain, the root state included. The arena capacity grows in
powers of two, so it exceeds the nominal size: 100 MiB of elements occupy a 4 Mi-slot arena
(about 151 MB). The first clone of each size is checked against its source with a content
digest: values field by field, and each arena's counts, slots and generations. The clone runs
with the first available compiler's build (gcc); it is runtime code and has no compiler
dimension in the output.
