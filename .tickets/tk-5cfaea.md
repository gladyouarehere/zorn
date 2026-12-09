---
id: tk-5cfaea
type: task
status: open
priority: high
title: Optimize byte iteration and indexed loads used by CRC32
created_at: 2026-12-08T14:32:20Z
updated_at: 2026-12-09T08:01:42Z
created_by: omp-perf-planning
model: openai-codex/gpt-6.2-astra
tags: performance, c-parity, fast-bench, benchmark, production-optimization, focus
depends_on: tk-c08607, tk-9a1782
---

Improve the shipped language implementation using the selectable Zorn/C17 case as its reproducer. Build the short case first if missing, then freeze it for baseline and candidate. Background: bench/cross-language/bytes/{workload.zorn,native.c,byte_smoke.py,README.md}, bench/cross-language/bytes_bench.py.

## Owned Files
Production scope: compiler/crates/zorn-codegen-c/src/lower.rs and a focused regression under compiler/crates/zorn-codegen-c/tests/. Record which path the profile supports before editing a shared file.
Measurement scope: bench/steady/cases/crc32.py; its own focused oracle/adapter tests (e.g. bench/steady/cases/test_crc32.py). Reuse the existing sources below without changing the full-suite defaults. No changes to the common runner or other families' cases.

## Production experiment
Try a checked contiguous byte-scan or proven range for lookup indexes seen in the CRC inner loop. Retain the scalar trap for shorter tables/tails and the same safepoint cadence. Test an out-of-bounds case and use another table-lookup consumer; no CRC builtin or hardware shortcut for just this case.

## Work and correctness
Time the existing IEEE CRC32 over 64 KiB of the deterministic mixed byte corpus, including table construction if the matched full case includes it. Charge it equally and report ns/byte. No hardware CRC32C shortcut or zlib on just one side; the oracle is independent of the two measured implementations.
Independent acceptance: use zlib.crc32 outside the clock plus empty and 123456789 known answer 0xCBF43926. A changed last byte must change the expected result; do not time the other hashes or compression.

## Acceptance and verification
- Build/run only the selected real verified Zorn workload and an idiomatic hand-written C17 reference with the same backend, shipped -O2/FP settings, fixture/seed, algorithm, workload units and timed boundary. No alternate language called C, unchecked Zorn, fake work, stub, or changes to the production tests to get a better ratio. Report any meaningful representation differences. Use the common case protocol from tk-c08607.
- Return the raw alternating pinned pairs, ns per stated unit, median T(Zorn)/T(C), range, checksum and whole-command wall time. Compare a saved JSON with `--baseline`; refuse a different workload/fixture/settings or wrong result. Aim for 3–10 s warm; the entire successful command must take strictly <60 s including startup, incremental builds and validation (outer 55 s deadline; preparation of the image/toolchain separately and explicitly). Do not cut correctness checks to meet the deadline. Batch tiny kernels enough to exceed timer noise on both sides; do not time the independent oracle.
- Pick CPU from the allowed affinity mask, for example `CPU=$(python3 -c 'import os; print(min(os.sched_getaffinity(0)))')`. Run from the repository root in the shared benchmark image. Verify from the shell:
  time timeout -k 2s 55s bench/docker/run.sh focus --cpu "$CPU" -- crc32
  Save a baseline in an --io-dir mount and repeat with `--baseline /io-work/base.json`; run the case-specific positive and negative oracle tests. Record actual end-to-end times and ratios in the ticket. A `hold` is a valid measurement but does not close this optimization ticket. No full matrix or performance qualification.

## Required: optimize the shipped compiler or runtime
Apply AGENTS.md § Comparative benchmarks: the measurement is the starting line, not the deliverable. Build one real, generally applicable candidate in the shipped compiler, code generator, verifier-backed lowering or native target runtime on this case's hot path so ordinary unchanged programs benefit. The same agent who establishes the baseline owns this trial. Do NOT rewrite Zorn source (including benchmarks, examples, apps or Zorn libraries), change the algorithm/representation of the test program or tune the peer. Benchmark-only edits, running the same binary twice, disassembly by itself, adjusting inputs/C, or a recommendation for later do not satisfy this ticket. Keep the workload, C control, oracle, compiler flags, safety checks and timed scope fixed across the comparison.

1. Get an unchanged baseline on the same core/image. Locate a cost in the real execution path and state a falsifiable hypothesis (symbol, cost, expected effect). Implement the production diff in the claimed worktree; preserve the first failing trap, evaluation order, safepoints, checked bounds/overflow, borrow and ABI contracts. No benchmark-specific branch or delegating the Zorn work to C.
2. Exercise the changed behavior and its callers: run a focused correctness/regression test including the relevant edge case, then the short checked Zorn/C case before and after the patch. Record exact base/candidate revisions or recoverable patch, commands, oracle/checksum, absolute Zorn and C times, paired ratio/range, core and whole-command time. Use the existing <60 s command-to-JSON loop (target 3–10 s warm); no long qualification between edits.
3. Keep a safe measured win; `advance` (>=10% absolute and normalized, C within 5%, disjoint paired ranges) warrants the next neighboring case/real app. `hold` rejects the candidate; it is NOT ticket completion. Do not merge a regression. Confirm a win on a different ordinary program exercising the same path. If a credible second mechanism exists after rejection, try it in production code and repeat. If no safe win remains, preserve the rejected diff/results in a recoverable handoff, state what failed and the next decision, and release open for the owner. Do not silently close a gap because it was measured or because the first idea failed. Normal `done` needs an integrated production change with passing correctness tests and reproducible benefit; a negative-only close requires the owner's explicit decision. Never manufacture a win on a case already at parity.

## Log
- 2026-12-08T14:32:20Z [omp-perf-planning] created
- 2026-12-08T15:03:00Z [omp-perf-planning] updated
- 2026-12-08T15:09:28Z [omp-perf-planning] updated
- 2026-12-09T03:34:24Z [claude/gemm-opus] cancel: Cancelled by owner decision 2026-12-09: comparative benchmarks (Zorn against C and other languages) are worked one case at a time. The only open comparative ticket is the focus tk-901423 (gemm-ikj at n=64). This ticket is listed in the queue in DESIGN.md §10.9; reopen it from there once the focus is done. The reproducer and the acceptance loop in this record stay valid.
- 2026-12-09T08:01:10Z [omp-focus] updated
- 2026-12-09T08:01:10Z [omp-focus] note: Clang-first focus: inspect production -O2 crc32 over 64 KiB before implementing. First hypothesis: a repeated bytes_get bounds/header load survives despite for i in 0..bytes_len(in data). If Clang already eliminates it, inspect the next measured cost rather than introducing a redundant proof (masked array accesses already folded on steady arrays). Keep table construction in both timed regions. Compare both backends with their own matched C, explicitly forward CC into the container and verify reported versions. Use zlib.crc32 off-clock; validate empty, known answer and changed last byte. Preserve traps and poll boundaries; confirm any win on a different immutable byte scan. Follow tk-9a1782 interleaved verified-binary protocol if tk-198d5c still prevents direct comparison.
- 2026-12-09T08:01:42Z [omp-focus] reopen: Next and only comparative focus per DESIGN §10.9 (f52c982824): IEEE CRC32 over 64 KiB, Clang first, GCC regression check.
