---
id: tk-fc92bc
type: task
status: cancelled
priority: medium
title: Optimize a shared production hot path identified by the sub-minute C-parity tour
created_at: 2026-12-08T14:34:11Z
updated_at: 2026-12-09T03:34:24Z
created_by: omp-perf-planning
model: openai-codex/gpt-6.2-astra
tags: performance, c-parity, fast-bench, reporting, production-optimization
depends_on: tk-c08607, tk-7c50a0, tk-52455d
---

Give an agent an overview without queuing twenty individual builds or running the qualification suite. Reuse the same focus engine/results, not a second timing implementation.

## Owned Files
Production: a profiled common operation in compiler/crates/zorn-codegen-c/src/lower.rs or runtime/include/zorn_rt.h and its focused codegen/runtime regression.
Tour/verification: bench/steady/focus.py, bench/docker/run.sh if needed for one container invocation, bench/test_report.py, bench/README.md. Do not change any compared Zorn program, peer, oracle or release gate. The tour itself is only a measuring instrument.

## Acceptance
- One documented opt-in `bench/docker/run.sh focus --cpu N -- --tour` runs a fixed, disclosed representative set: existing `calls` and `arrays`, plus `utf8-words` and `vm-dispatch`. One startup, shared build products where safe, serial timings on one core. The whole tour must complete in <60 s, target <=20 s warm, with the same outer ~55 s deadline and cleanup. Time from shell launch through final JSON including builds. Never silently omit a selected row, shorten validation, hide a timeout in a green report, or claim the tour is the entire catalog.
- Summarize the raw checked/C times, stable case identity, per-case median T(Zorn)/T(C), paired range and excess ns per comparable operation. Permit ranking already-saved compatible focus JSONs for ALL registered cases without rerunning anything; label cached measurements with their revision/date and settings, distinguish offline data from newly measured samples, reject conflicting baselines. Do not sum unlike units, average GCC/Clang or let a tiny kernel ratio stand for whole-language speed.
- The measuring agent must itself patch and test one common production mechanism that explains a measured gap on the selected rows, and confirm the effect on another unchanged program; separate a ratio <=1 from convincing evidence it beats C (a range straddling 1 is inconclusive). Keep the existing advance/hold criteria for before/after. New cases must be runnable individually; tour is a promotion step, not an always-on CI gate.

## Verification
With the image prepared, externally time `timeout -k 2s 55s bench/docker/run.sh focus --cpu "$CPU" -- --tour`. Show all four validated rows and real elapsed time; test saved reports on both sides of parity, a noisy tie, a stale/incompatible report, missing row and global timeout. No full benchmark, release run or all-language build.

## Required: optimize the shipped compiler or runtime
Apply AGENTS.md § Comparative benchmarks: the measurement is the starting line, not the deliverable. Build one real, generally applicable candidate in the shipped compiler, code generator, verifier-backed lowering or native target runtime on this case's hot path so ordinary unchanged programs benefit. The same agent who establishes the baseline owns this trial. Do NOT rewrite Zorn source (including benchmarks, examples, apps or Zorn libraries), change the algorithm/representation of the test program or tune the peer. Benchmark-only edits, running the same binary twice, disassembly by itself, adjusting inputs/C, or a recommendation for later do not satisfy this ticket. Keep the workload, C control, oracle, compiler flags, safety checks and timed scope fixed across the comparison.

1. Get an unchanged baseline on the same core/image. Locate a cost in the real execution path and state a falsifiable hypothesis (symbol, cost, expected effect). Implement the production diff in the claimed worktree; preserve the first failing trap, evaluation order, safepoints, checked bounds/overflow, borrow and ABI contracts. No benchmark-specific branch or delegating the Zorn work to C.
2. Exercise the changed behavior and its callers: run a focused correctness/regression test including the relevant edge case, then the short checked Zorn/C case before and after the patch. Record exact base/candidate revisions or recoverable patch, commands, oracle/checksum, absolute Zorn and C times, paired ratio/range, core and whole-command time. Use the existing <60 s command-to-JSON loop (target 3–10 s warm); no long qualification between edits.
3. Keep a safe measured win; `advance` (>=10% absolute and normalized, C within 5%, disjoint paired ranges) warrants the next neighboring case/real app. `hold` rejects the candidate; it is NOT ticket completion. Do not merge a regression. Confirm a win on a different ordinary program exercising the same path. If a credible second mechanism exists after rejection, try it in production code and repeat. If no safe win remains, preserve the rejected diff/results in a recoverable handoff, state what failed and the next decision, and release open for the owner. Do not silently close a gap because it was measured or because the first idea failed. Normal `done` needs an integrated production change with passing correctness tests and reproducible benefit; a negative-only close requires the owner's explicit decision. Never manufacture a win on a case already at parity.

## Log
- 2026-12-08T14:34:11Z [omp-perf-planning] created
- 2026-12-08T15:05:30Z [omp-perf-planning] updated
- 2026-12-08T15:09:28Z [omp-perf-planning] updated
- 2026-12-09T03:34:24Z [claude/gemm-opus] cancel: Cancelled by owner decision 2026-12-09: comparative benchmarks (Zorn against C and other languages) are worked one case at a time. The only open comparative ticket is the focus tk-901423 (gemm-ikj at n=64). This ticket is listed in the queue in DESIGN.md §10.9; reopen it from there once the focus is done. The reproducer and the acceptance loop in this record stay valid.
