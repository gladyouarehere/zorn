---
id: tk-d31aad
type: improvement
status: open
priority: high
title: Test bounds elimination for masked indices in fixed arrays without weakening traps
created_at: 2026-12-08T14:34:11Z
updated_at: 2026-12-08T14:34:11Z
created_by: omp-perf-planning
model: openai-codex/gpt-6.2-astra
tags: performance, c-parity, fast-bench, optimization
depends_on: tk-6bbc67
---

The success criterion is faster checked production code relative to real C, not a faster benchmark fixture. bench/programs/arrays.zorn computes `j=cast<usize>(s.a[i-1] & 4095)` and indexes a 4096-element array. Existing range_bounds handles counted-loop variables; this ticket tests the separate data-dependent masked-unsigned-index fact, not a repeat of loop range elision.

## Owned Files
compiler/crates/zorn-codegen-c/src/lower.rs (fixed-array index proof only), compiler/crates/zorn-codegen-c/tests/array_extent.rs or a dedicated masked-index test. No change to recursion/arithmetic lowering or runtime ABI. Do not change the workload, C baseline, released performance budgets or language semantics. Keep any shared-file edits confined to the stated proof/lowering.

## Experiment
Compare emitted C and optimized code for the shipped checked case before editing. If an unnecessary dynamic check remains, reuse the existing proven-in-bounds array address path for unsigned `x & literal_mask` (possibly a value-preserving cast/immutable binding) only when mask < actual fixed array length. Retain checks on the producer access and casts that can trap, mutable values, nonconstant masks and other unproven paths. No generic range analysis or raw arithmetic in generated C.

## Acceptance and verification
Pick CPU from the allowed affinity mask, for example `CPU=$(python3 -c 'import os; print(min(os.sched_getaffinity(0)))')`. Run from the repository root in the shared benchmark image. Start with `OUT=$(mktemp -d)` and `time timeout -k 2s 55s bench/docker/run.sh focus --cpu "$CPU" -- arrays > "$OUT/base.json"`. Make one production change, run the narrowly scoped correctness checks, then `time timeout -k 2s 55s bench/docker/run.sh focus --cpu "$CPU" --io-dir "$OUT" -- arrays --baseline /io-work/base.json > "$OUT/candidate.json"`. A repeated developer iteration (including the incremental build, verification in the benchmark and JSON) must take strictly <60 s, targeting 3–10 s warm. Prepare the image separately; no full benchmark suite. Pin the same core, compiler and flags. Compare the absolute median, six paired ratios T(Zorn)/T(C), range, checksum and whole-command time.
- Run the targeted array/codegen tests. Cover mask == len-1, mask == len (a reachable bounds trap), non-power-of-two array, a changed index binding and an effectful index expression evaluated exactly once. Keep the existing three-step checksum and final results.
- Preserve traps, evaluation order, stack limits and deadline safepoints; never remove a dynamically required check or use an unchecked build as the headline. Only keep a candidate on the established `advance` rule (>=10% in both absolute and normalized time, stable C within 5%, separated paired ranges). Then check the existing matrix case; regression on a checked out-of-bounds test is a rejection with a separately timed short command. If the backend already does it, the proof is not sound, or the measurements say `hold`, do not ship speculative code; record the generated evidence/paired results and exact reason, so the next agent does not repeat the experiment. No universal C-speed claim from a single result.

## Log
- 2026-12-08T14:34:11Z [omp-perf-planning] created
