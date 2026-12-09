---
id: tk-ddde89
type: task
status: open
priority: medium
title: Optimize checked byte-scanning loops used by the source lexer
created_at: 2026-12-08T14:32:20Z
updated_at: 2026-12-09T09:22:17Z
created_by: omp-perf-planning
model: openai-codex/gpt-6.2-astra
tags: performance, c-parity, fast-bench, benchmark, production-optimization, focus
depends_on: tk-c08607, tk-5cfaea
---

## Current focus after CRC32
Use `oracle.py:source_fixture(32768)` (SHA-256 `78ff7c7690c2441aaa927a397929ef213b9e4b8bb46d4f59f349300dd08313b8`). Checked with `lex_expected`: 7,860 tokens, span/kind hash 3471826322, counts [1866,674,607,153,449,3975,136]. An unterminated string in `let x="bad` reports byte 6. Run the independent oracle outside the timer.

Profile Clang first, compare each backend to its own C17 control, and check GCC for regression. In `workload.zorn:run_lex` inspect the identifier/digit scans guarded by `pos < n` and the one-byte lookahead. Determine in optimized code whether a redundant byte-load check survives before changing lowering. CRC32 already rejected blanket immutable-header snapshots. Preserve short-circuit evaluation, first trap and required while polls. Where tk-198d5c blocks `--baseline`, retain the originals and interleave verified binaries only after checking identical fixture, controls, oracle, compiler flags and CPU. Run `bench/docker/run.sh focus --prepare -- source-lexer` outside the timed budget.

Improve the shipped language implementation using the selectable Zorn/C17 case as its reproducer. Build the short case first if missing, then freeze it for baseline and candidate. Background: bench/cross-language/regex_lexer/{workload.zorn,kernels.c,native.c,oracle.py,README.md}.

## Owned Files
Production scope: compiler/crates/zorn-codegen-c/src/lower.rs and a focused regression under compiler/crates/zorn-codegen-c/tests/. Record which path the profile supports before editing a shared file.
Measurement scope: bench/steady/cases/source-lexer.py; its own focused oracle/adapter tests (e.g. bench/steady/cases/test_source_lexer.py). Reuse the existing sources below without changing the full-suite defaults. No changes to the common runner or other families' cases.

## Production experiment
Locate repeated cursor bounds/length checks in the real generated lexer. Prototype a generally sound scan-loop lowering; preserve tail conditions, first failing access and polling. Test a boundary on a short buffer and reuse the proof on a non-lexer scan.

## Work and correctness
Use the existing source generator on a ~32 KiB fixture of complete tokens, and only its lexer mode. Same comments, strings, identifier and boundary rules in both; record bytes and tokens processed and ns/byte. Do not time NFA/DFA construction, a regex library, all patterns or all languages.
Independent acceptance: use the independent lexer oracle for token counts and its complete documented token result/fingerprint. Include adjacent tokens, quoted escapes and comments with an end-of-input boundary; detect a deliberately misclassified token even if input length is unchanged.

## Acceptance and verification
- Build/run only the selected real verified Zorn workload and an idiomatic hand-written C17 reference with the same backend, shipped -O2/FP settings, fixture/seed, algorithm, workload units and timed boundary. No alternate language called C, unchecked Zorn, fake work, stub, or changes to the production tests to get a better ratio. Report any meaningful representation differences. Use the common case protocol from tk-c08607.
- Return the raw alternating pinned pairs, ns per stated unit, median T(Zorn)/T(C), range, checksum and whole-command wall time. Compare a saved JSON with `--baseline`; refuse a different workload/fixture/settings or wrong result. Aim for 3–10 s warm; the entire successful command must take strictly <60 s including startup, incremental builds and validation (outer 55 s deadline; preparation of the image/toolchain separately and explicitly). Do not cut correctness checks to meet the deadline. Batch tiny kernels enough to exceed timer noise on both sides; do not time the independent oracle.
- Pick CPU from the allowed affinity mask, for example `CPU=$(python3 -c 'import os; print(min(os.sched_getaffinity(0)))')`. Run from the repository root in the shared benchmark image. Verify from the shell:
  time timeout -k 2s 55s bench/docker/run.sh focus --cpu "$CPU" -- source-lexer
  Save a baseline in an --io-dir mount and repeat with `--baseline /io-work/base.json`; run the case-specific positive and negative oracle tests. Record actual end-to-end times and ratios in the ticket. A `hold` is a valid measurement but does not close this optimization ticket. No full matrix or performance qualification.

## Required: optimize the shipped compiler or runtime
Apply AGENTS.md § Comparative benchmarks: the measurement is the starting line, not the deliverable. Build one real, generally applicable candidate in the shipped compiler, code generator, verifier-backed lowering or native target runtime on this case's hot path so ordinary unchanged programs benefit. The same agent who establishes the baseline owns this trial. Do NOT rewrite Zorn source (including benchmarks, examples, apps or Zorn libraries), change the algorithm/representation of the test program or tune the peer. Benchmark-only edits, running the same binary twice, disassembly by itself, adjusting inputs/C, or a recommendation for later do not satisfy this ticket. Keep the workload, C control, oracle, compiler flags, safety checks and timed scope fixed across the comparison.

1. Get an unchanged baseline on the same core/image. Locate a cost in the real execution path and state a falsifiable hypothesis (symbol, cost, expected effect). Implement the production diff in the claimed worktree; preserve the first failing trap, evaluation order, safepoints, checked bounds/overflow, borrow and ABI contracts. No benchmark-specific branch or delegating the Zorn work to C.
2. Exercise the changed behavior and its callers: run a focused correctness/regression test including the relevant edge case, then the short checked Zorn/C case before and after the patch. Record exact base/candidate revisions or recoverable patch, commands, oracle/checksum, absolute Zorn and C times, paired ratio/range, core and whole-command time. Use the existing <60 s command-to-JSON loop (target 3–10 s warm); no long qualification between edits.
3. Keep a safe measured win; `advance` (>=10% absolute and normalized, C within 5%, disjoint paired ranges) warrants the next neighboring case/real app. `hold` rejects the candidate; it is NOT ticket completion. Do not merge a regression. Confirm a win on a different ordinary program exercising the same path. If a credible second mechanism exists after rejection, try it in production code and repeat. If no safe win remains, preserve the rejected diff/results in a recoverable handoff, state what failed and the next decision, and release open for the owner. Do not silently close a gap because it was measured or because the first idea failed. Normal `done` needs an integrated production change with passing correctness tests and reproducible benefit; a negative-only close requires the owner's explicit decision. Never manufacture a win on a case already at parity.

## Log
- 2026-12-08T14:32:20Z [omp-perf-planning] created
- 2026-12-08T15:03:01Z [omp-perf-planning] updated
- 2026-12-08T15:09:28Z [omp-perf-planning] updated
- 2026-12-09T03:34:24Z [claude/gemm-opus] cancel: Cancelled by owner decision 2026-12-09: comparative benchmarks (Zorn against C and other languages) are worked one case at a time. The only open comparative ticket is the focus tk-901423 (gemm-ikj at n=64). This ticket is listed in the queue in DESIGN.md §10.9; reopen it from there once the focus is done. The reproducer and the acceptance loop in this record stay valid.
- 2026-12-09T09:21:59Z [omp-focus-handoff] updated
- 2026-12-09T09:22:17Z [omp-focus-handoff] reopen: Selected as next comparative focus for an implementing agent, per DESIGN §10.9 (71555611ed). Use the pinned 32 KiB fixture and Clang first.
