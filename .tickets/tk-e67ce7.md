---
id: tk-e67ce7
type: task
status: open
priority: high
title: Separate recursive branching from deep call chains against C
created_at: 2026-12-08T14:31:05Z
updated_at: 2026-12-08T14:31:05Z
created_by: omp-perf-planning
model: openai-codex/gpt-6.2-astra
tags: performance, c-parity, fast-bench, benchmark
depends_on: tk-c08607
---

Ship a selectable Zorn versus C17 developer benchmark under the existing focus command, not another all-language run. Background: bench/programs/calls.zorn, bench/ref/calls.c, bench/RESULTS.md (tk-766da5). The original combined checked baseline is about 3.8x GCC C; its two call shapes are not separately timed.

## Owned Files
bench/steady/cases/calls-tree.py, bench/steady/cases/calls-depth.py; its own focused oracle/adapter tests (e.g. bench/steady/cases/test_calls_tree.py). New isolated fixtures bench/programs/calls-{tree,depth}.zorn and bench/ref/calls-{tree,depth}.c if needed. Do not edit the existing combined cells. No changes to the common runner or other families' cases.

## Work and correctness
Deliver independently selectable calls-tree (fib(25)) and calls-depth (depth(2000)); both use runtime-supplied sizes and the original algorithms. Preserve the combined calls case for absolute comparisons; never substitute a loop, memoized Fibonacci, or a switch on the fixture in either program. One invocation selects just one shape.
Independent acceptance: fib(25)=75025; depth(2000)=2000. Verify zero/one and a second nontrivial size with an iterative oracle outside the timer. Verify result and number of top-level invocations without instrumenting recursive edges on just one side.

## Acceptance and verification
- Build/run only the selected real verified Zorn workload and an idiomatic hand-written C17 reference with the same backend, shipped -O2/FP settings, fixture/seed, algorithm, workload units and timed boundary. No alternate language called C, unchecked Zorn, fake work, stub, or changes to the production tests to get a better ratio. Report any meaningful representation differences. Use the common case protocol from tk-c08607.
- Return the raw alternating pinned pairs, ns per stated unit, median T(Zorn)/T(C), range, checksum and whole-command wall time. Compare a saved JSON with `--baseline`; refuse a different workload/fixture/settings or wrong result. Aim for 3–10 s warm; the entire successful command must take strictly <60 s including startup, incremental builds and validation (outer 55 s deadline; preparation of the image/toolchain separately and explicitly). Do not cut correctness checks to meet the deadline. Batch tiny kernels enough to exceed timer noise on both sides; do not time the independent oracle.
- Pick CPU from the allowed affinity mask, for example `CPU=$(python3 -c 'import os; print(min(os.sched_getaffinity(0)))')`. Run from the repository root in the shared benchmark image. Verify from the shell:
  time timeout -k 2s 55s bench/docker/run.sh focus --cpu "$CPU" -- calls-tree
  time timeout -k 2s 55s bench/docker/run.sh focus --cpu "$CPU" -- calls-depth
  Save a baseline in an --io-dir mount and repeat with `--baseline /io-work/base.json`; run the case-specific positive and negative oracle tests. Record actual end-to-end times and ratios in the ticket. `hold` is valid; advance to a neighboring kernel or real app only on the common >=10% absolute and normalized win with stable C and separated ranges. No full matrix or performance qualification. No production optimization required to deliver this measurement.

## Log
- 2026-12-08T14:31:05Z [omp-perf-planning] created
