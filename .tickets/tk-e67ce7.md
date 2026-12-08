---
id: tk-e67ce7
type: task
status: open
priority: high
title: Optimize recursive calls and deep call chains in checked code generation
created_at: 2026-12-08T14:31:05Z
updated_at: 2026-12-08T15:09:27Z
created_by: omp-perf-planning
model: openai-codex/gpt-6.2-astra
tags: performance, c-parity, fast-bench, benchmark, production-optimization
depends_on: tk-c08607
---

Improve the shipped language implementation using the selectable Zorn/C17 case as its reproducer. Build the short case first if missing, then freeze it for baseline and candidate. Background: bench/programs/calls.zorn, bench/ref/calls.c, bench/RESULTS.md (tk-766da5). The original combined checked baseline is about 3.8x GCC C; its two call shapes are not separately timed.

## Owned Files
Production scope: compiler/crates/zorn-codegen-c/src/lower.rs and a focused regression under compiler/crates/zorn-codegen-c/tests/. Record which path the profile supports before editing a shared file.
Measurement scope: bench/steady/cases/calls-tree.py, bench/steady/cases/calls-depth.py; its own focused oracle/adapter tests (e.g. bench/steady/cases/test_calls_tree.py). New isolated fixtures bench/programs/calls-{tree,depth}.zorn and bench/ref/calls-{tree,depth}.c if needed. Do not edit the existing combined cells. No changes to the common runner or other families' cases.

## Production experiment
Use the split cases to locate the cost of entry checks and returning calls. Try a generally valid change to entry-check lowering or frame materialization for calls; unlike tk-e963d3 this is not about decrements. Keep a check at every required entry and preserve stack-overflow/interrupt sites. Test shallow and deep paths and use combined calls as the neighbor.

## Work and correctness
Deliver independently selectable calls-tree (fib(25)) and calls-depth (depth(2000)); both use runtime-supplied sizes and the original algorithms. Preserve the combined calls case for absolute comparisons; never substitute a loop, memoized Fibonacci, or a switch on the fixture in either program. One invocation selects just one shape.
Independent acceptance: fib(25)=75025; depth(2000)=2000. Verify zero/one and a second nontrivial size with an iterative oracle outside the timer. Verify result and number of top-level invocations without instrumenting recursive edges on just one side.

## Acceptance and verification
- Build/run only the selected real verified Zorn workload and an idiomatic hand-written C17 reference with the same backend, shipped -O2/FP settings, fixture/seed, algorithm, workload units and timed boundary. No alternate language called C, unchecked Zorn, fake work, stub, or changes to the production tests to get a better ratio. Report any meaningful representation differences. Use the common case protocol from tk-c08607.
- Return the raw alternating pinned pairs, ns per stated unit, median T(Zorn)/T(C), range, checksum and whole-command wall time. Compare a saved JSON with `--baseline`; refuse a different workload/fixture/settings or wrong result. Aim for 3–10 s warm; the entire successful command must take strictly <60 s including startup, incremental builds and validation (outer 55 s deadline; preparation of the image/toolchain separately and explicitly). Do not cut correctness checks to meet the deadline. Batch tiny kernels enough to exceed timer noise on both sides; do not time the independent oracle.
- Pick CPU from the allowed affinity mask, for example `CPU=$(python3 -c 'import os; print(min(os.sched_getaffinity(0)))')`. Run from the repository root in the shared benchmark image. Verify from the shell:
  time timeout -k 2s 55s bench/docker/run.sh focus --cpu "$CPU" -- calls-tree
  time timeout -k 2s 55s bench/docker/run.sh focus --cpu "$CPU" -- calls-depth
  Save a baseline in an --io-dir mount and repeat with `--baseline /io-work/base.json`; run the case-specific positive and negative oracle tests. Record actual end-to-end times and ratios in the ticket. A `hold` is a valid measurement but does not close this optimization ticket. No full matrix or performance qualification.

## Required: optimize the shipped compiler or runtime
Apply AGENTS.md § Comparative benchmarks: the measurement is the starting line, not the deliverable. Build one real, generally applicable candidate in the shipped compiler, code generator, verifier-backed lowering or native target runtime on this case's hot path so ordinary unchanged programs benefit. The same agent who establishes the baseline owns this trial. Do NOT rewrite Zorn source (including benchmarks, examples, apps or Zorn libraries), change the algorithm/representation of the test program or tune the peer. Benchmark-only edits, running the same binary twice, disassembly by itself, adjusting inputs/C, or a recommendation for later do not satisfy this ticket. Keep the workload, C control, oracle, compiler flags, safety checks and timed scope fixed across the comparison.

1. Get an unchanged baseline on the same core/image. Locate a cost in the real execution path and state a falsifiable hypothesis (symbol, cost, expected effect). Implement the production diff in the claimed worktree; preserve the first failing trap, evaluation order, safepoints, checked bounds/overflow, borrow and ABI contracts. No benchmark-specific branch or delegating the Zorn work to C.
2. Exercise the changed behavior and its callers: run a focused correctness/regression test including the relevant edge case, then the short checked Zorn/C case before and after the patch. Record exact base/candidate revisions or recoverable patch, commands, oracle/checksum, absolute Zorn and C times, paired ratio/range, core and whole-command time. Use the existing <60 s command-to-JSON loop (target 3–10 s warm); no long qualification between edits.
3. Keep a safe measured win; `advance` (>=10% absolute and normalized, C within 5%, disjoint paired ranges) warrants the next neighboring case/real app. `hold` rejects the candidate; it is NOT ticket completion. Do not merge a regression. Confirm a win on a different ordinary program exercising the same path. If a credible second mechanism exists after rejection, try it in production code and repeat. If no safe win remains, preserve the rejected diff/results in a recoverable handoff, state what failed and the next decision, and release open for the owner. Do not silently close a gap because it was measured or because the first idea failed. Normal `done` needs an integrated production change with passing correctness tests and reproducible benefit; a negative-only close requires the owner's explicit decision. Never manufacture a win on a case already at parity.

## Log
- 2026-12-08T14:31:05Z [omp-perf-planning] created
- 2026-12-08T15:02:59Z [omp-perf-planning] updated
- 2026-12-08T15:09:27Z [omp-perf-planning] updated
