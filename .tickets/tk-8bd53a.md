---
id: tk-8bd53a
type: task
status: cancelled
priority: medium
title: Use the coverage map to find and optimize an uncovered compiler or runtime hot path
created_at: 2026-12-08T14:36:31Z
updated_at: 2026-12-09T03:34:24Z
created_by: omp-perf-planning
model: openai-codex/gpt-6.2-astra
tags: performance, c-parity, fast-bench, catalog, production-optimization
depends_on: tk-c08607
---

The project already has many long bench/cross-language matrices plus live-edit, storage, Linux application, frontend and release qualification runners. Make it clear what an agent should actually run on an edit. The index is the input, not completion. Select a meaningful uncovered or unassigned comparable hot path and implement a general compiler/runtime candidate on it yourself; do not execute the old full matrices.

## Owned Files
Production: the identified case-specific operation in runtime/include/zorn_rt.h or compiler/crates/zorn-codegen-c/src/lower.rs, plus its scoped runtime/tests/ or codegen regression (record the chosen mechanism and coordinate any shared touch before editing).
Catalog: bench/README.md (a compact index or single link), bench/cross-language/README.md only if a stale iteration example needs pointing at that index. Work only in a dedicated section; no change to the workloads, shared runner, release gates or other tickets.

## Acceptance
- Inventory every existing benchmark family on the integrated branch. Map each to its implemented cheap C selector, its already-filed fast-bench ticket and intended selector (clearly labelled planned), or a concrete reason that pure C runtime parity would be an unfair metric (e.g. live migration or cold storage durability qualification). Distinguish application startup/I/O from CPU throughput; never label a C++ or unchecked row C.
- Give the copyable baseline → one change → same pinned-core comparison command and the <60 s command-to-JSON bound (target 3–10 s warm). Link rather than duplicating the focus protocol; no 10–20 minute command is an iteration recommendation. Where no equivalent fast lane exists for a meaningful C-comparable workload, identify its actual fixture, C source or missing C reference, correctness oracle and concrete sub-minute reducer. Do the first actual implementation trial yourself; only unselected coverage gaps may become additional, deduplicated tasks; no idea tickets and no mechanical one-ticket-per-language expansion.
- Mark a point ratio <=1 as a workload result, not a universal language claim. Keep the existing long jobs as explicit manual release/qualification runs, not prerequisites for each edit or this ticket. Do not promise future selectors already exist.

## Verification
Cross-check paths/selector names against bench/steady/focus.py, the case list and the upstream bench/cross-language runners, and ticket IDs against `agenticket show`. Confirm examples run only the named case or the cheap catalog listing (`bench/docker/run.sh focus -- --list`); also test the production candidate and compare its fixed workload before and after; never run a full suite to write the index.

## Required: optimize the shipped compiler or runtime
Apply AGENTS.md § Comparative benchmarks: the measurement is the starting line, not the deliverable. Build one real, generally applicable candidate in the shipped compiler, code generator, verifier-backed lowering or native target runtime on this case's hot path so ordinary unchanged programs benefit. The same agent who establishes the baseline owns this trial. Do NOT rewrite Zorn source (including benchmarks, examples, apps or Zorn libraries), change the algorithm/representation of the test program or tune the peer. Benchmark-only edits, running the same binary twice, disassembly by itself, adjusting inputs/C, or a recommendation for later do not satisfy this ticket. Keep the workload, C control, oracle, compiler flags, safety checks and timed scope fixed across the comparison.

1. Get an unchanged baseline on the same core/image. Locate a cost in the real execution path and state a falsifiable hypothesis (symbol, cost, expected effect). Implement the production diff in the claimed worktree; preserve the first failing trap, evaluation order, safepoints, checked bounds/overflow, borrow and ABI contracts. No benchmark-specific branch or delegating the Zorn work to C.
2. Exercise the changed behavior and its callers: run a focused correctness/regression test including the relevant edge case, then the short checked Zorn/C case before and after the patch. Record exact base/candidate revisions or recoverable patch, commands, oracle/checksum, absolute Zorn and C times, paired ratio/range, core and whole-command time. Use the existing <60 s command-to-JSON loop (target 3–10 s warm); no long qualification between edits.
3. Keep a safe measured win; `advance` (>=10% absolute and normalized, C within 5%, disjoint paired ranges) warrants the next neighboring case/real app. `hold` rejects the candidate; it is NOT ticket completion. Do not merge a regression. Confirm a win on a different ordinary program exercising the same path. If a credible second mechanism exists after rejection, try it in production code and repeat. If no safe win remains, preserve the rejected diff/results in a recoverable handoff, state what failed and the next decision, and release open for the owner. Do not silently close a gap because it was measured or because the first idea failed. Normal `done` needs an integrated production change with passing correctness tests and reproducible benefit; a negative-only close requires the owner's explicit decision. Never manufacture a win on a case already at parity.

## Log
- 2026-12-08T14:36:31Z [omp-perf-planning] created
- 2026-12-08T15:05:30Z [omp-perf-planning] updated
- 2026-12-08T15:09:28Z [omp-perf-planning] updated
- 2026-12-09T03:34:24Z [claude/gemm-opus] cancel: Cancelled by owner decision 2026-12-09: comparative benchmarks (Zorn against C and other languages) are worked one case at a time. The only open comparative ticket is the focus tk-901423 (gemm-ikj at n=64). This ticket is listed in the queue in DESIGN.md §10.9; reopen it from there once the focus is done. The reproducer and the acceptance loop in this record stay valid.
