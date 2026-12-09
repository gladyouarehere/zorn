---
id: tk-d31aad
type: improvement
status: open
priority: high
title: Optimize fixed-array indexing by proving masked bounds in the backend
created_at: 2026-12-08T14:34:11Z
updated_at: 2026-12-09T06:53:21Z
created_by: omp-perf-planning
model: openai-codex/gpt-6.2-astra
tags: performance, c-parity, fast-bench, optimization, production-optimization, focus
depends_on: tk-6bbc67, tk-c64cba
---

The success criterion is faster checked production code relative to real C, not a faster benchmark fixture. bench/programs/arrays.zorn computes `j=cast<usize>(s.a[i-1] & 4095)` and indexes a 4096-element array. Existing range_bounds handles counted-loop variables; this ticket tests the separate data-dependent masked-unsigned-index fact, not a repeat of loop range elision.

## Owned Files
compiler/crates/zorn-codegen-c/src/lower.rs (fixed-array index proof only), compiler/crates/zorn-codegen-c/tests/array_extent.rs or a dedicated masked-index test. No change to recursion/arithmetic lowering or runtime ABI. Do not change the workload, C baseline, released performance budgets or language semantics. Keep any shared-file edits confined to the stated proof/lowering.

## Experiment
Compare emitted C and optimized code for the shipped checked case before editing. If an unnecessary dynamic check remains, reuse the existing proven-in-bounds array address path for unsigned `x & literal_mask` (possibly a value-preserving cast/immutable binding) only when mask < actual fixed array length. Retain checks on the producer access and casts that can trap, mutable values, nonconstant masks and other unproven paths. No generic range analysis or raw arithmetic in generated C.

## Acceptance and verification
Pick CPU from the allowed affinity mask, for example `CPU=$(python3 -c 'import os; print(min(os.sched_getaffinity(0)))')`. Run from the repository root in the shared benchmark image. Start with `OUT=$(mktemp -d)` and `time timeout -k 2s 55s bench/docker/run.sh focus --cpu "$CPU" -- arrays > "$OUT/base.json"`. Make one production change, run the narrowly scoped correctness checks, then `time timeout -k 2s 55s bench/docker/run.sh focus --cpu "$CPU" --io-dir "$OUT" -- arrays --baseline /io-work/base.json > "$OUT/candidate.json"`. A repeated developer iteration (including the incremental build, verification in the benchmark and JSON) must take strictly <60 s, targeting 3–10 s warm. Prepare the image separately; no full benchmark suite. Pin the same core, compiler and flags. Compare the absolute median, six paired ratios T(Zorn)/T(C), range, checksum and whole-command time.
- Run the targeted array/codegen tests. Cover mask == len-1, mask == len (a reachable bounds trap), non-power-of-two array, a changed index binding and an effectful index expression evaluated exactly once. Keep the existing three-step checksum and final results.
- Preserve traps, evaluation order, stack limits and deadline safepoints; never remove a dynamically required check or use an unchecked build as the headline. Only keep a candidate on the established `advance` rule (>=10% in both absolute and normalized time, stable C within 5%, separated paired ranges). Then check the existing matrix case in a separate short run; reject a regression in any checked out-of-bounds test. When the first proof yields no machine-code difference, test a distinct supported hot-path simplification on this case rather than closing on static analysis. No universal C-speed claim from a single result.

## Required: optimize the shipped compiler or runtime
Apply AGENTS.md § Comparative benchmarks: the measurement is the starting line, not the deliverable. Build one real, generally applicable candidate in the shipped compiler, code generator, verifier-backed lowering or native target runtime on this case's hot path so ordinary unchanged programs benefit. The same agent who establishes the baseline owns this trial. Do NOT rewrite Zorn source (including benchmarks, examples, apps or Zorn libraries), change the algorithm/representation of the test program or tune the peer. Benchmark-only edits, running the same binary twice, disassembly by itself, adjusting inputs/C, or a recommendation for later do not satisfy this ticket. Keep the workload, C control, oracle, compiler flags, safety checks and timed scope fixed across the comparison.

1. Get an unchanged baseline on the same core/image. Locate a cost in the real execution path and state a falsifiable hypothesis (symbol, cost, expected effect). Implement the production diff in the claimed worktree; preserve the first failing trap, evaluation order, safepoints, checked bounds/overflow, borrow and ABI contracts. No benchmark-specific branch or delegating the Zorn work to C.
2. Exercise the changed behavior and its callers: run a focused correctness/regression test including the relevant edge case, then the short checked Zorn/C case before and after the patch. Record exact base/candidate revisions or recoverable patch, commands, oracle/checksum, absolute Zorn and C times, paired ratio/range, core and whole-command time. Use the existing <60 s command-to-JSON loop (target 3–10 s warm); no long qualification between edits.
3. Keep a safe measured win; `advance` (>=10% absolute and normalized, C within 5%, disjoint paired ranges) warrants the next neighboring case/real app. `hold` rejects the candidate; it is NOT ticket completion. Do not merge a regression. Confirm a win on a different ordinary program exercising the same path. If a credible second mechanism exists after rejection, try it in production code and repeat. If no safe win remains, preserve the rejected diff/results in a recoverable handoff, state what failed and the next decision, and release open for the owner. Do not silently close a gap because it was measured or because the first idea failed. Normal `done` needs an integrated production change with passing correctness tests and reproducible benefit; a negative-only close requires the owner's explicit decision. Never manufacture a win on a case already at parity.

## Log
- 2026-12-08T14:34:11Z [omp-perf-planning] created
- 2026-12-08T15:05:30Z [omp-perf-planning] updated
- 2026-12-08T15:09:27Z [omp-perf-planning] updated
- 2026-12-09T03:34:24Z [claude/gemm-opus] cancel: Cancelled by owner decision 2026-12-09: comparative benchmarks (Zorn against C and other languages) are worked one case at a time. The only open comparative ticket is the focus tk-901423 (gemm-ikj at n=64). This ticket is listed in the queue in DESIGN.md §10.9; reopen it from there once the focus is done. The reproducer and the acceptance loop in this record stay valid.
- 2026-12-09T06:53:21Z [omp-fft] reopen: Sole active comparative focus after tk-c64cba. Baseline the unchanged steady arrays case with both GCC and Clang. A literal mask of 4095 bounds the data-dependent index into 4096 elements; verify that the optimized code still pays for it before changing lowering. Confirm any win on a second ordinary masked-index program, checking the other backend for regressions.
- 2026-12-09T06:53:21Z [agent] updated
