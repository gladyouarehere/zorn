---
id: tk-ecb580
type: task
status: open
priority: high
title: Reduce the measured native domain growth cost of owned Strings without changing Zorn code
created_at: 2026-12-08T14:19:11Z
updated_at: 2026-12-08T15:09:28Z
created_by: omp-perf-audit
model: openai-codex/gpt-6.2-astra
tags: performance, bench, production-optimization
depends_on: tk-aaa64e
---

Continue the previously completed measurement on the SAME ticket. Preserve commits a409de5, 26c1447 and 00a176e, the validated attribution fixtures and the unchanged String-consuming Zorn program. The old done note is historical evidence, not a Zorn optimization. At 256 KiB valid ASCII the uninstrumented fresh step measured 206.3 us; in the parallel instrumented measurement, 15 growth calls took 135.1 us of 203.5 us; retained capacity is a diagnostic only, never the headline. This case compares with C++ and is subject to the same rule as comparisons with C.

## Owned Files
runtime/src/domain.c and/or runtime/src/bytes.c (actual shared allocation mechanism), and runtime/tests/test_domain.c and runtime/tests/test_string.c. No rewriting Zorn, C++ control, UTF-8 benchmark, quota schedule, ABI or application. Coordinate with the Seq growth ticket before touching a shared allocator path.

## Production experiment
Trace why repeated growth allocates/touches additional pages; prototype a general safe change to block capacity/reallocation or avoid double-initializing bytes on a proven path. Keep newly exposed bytes zero as required, retain old ownership on failure, preserve alignment, quotas, interrupt behavior, checkpointability and deterministic cleanup. Test growing/shrinking/regrowing, real OOM and malformed input. Never substitute retained capacity for a fresh owned String. Confirm an improvement on an unchanged, non-text Bytes/Seq consumer.

## Verification
On each revision with the image prepared, run `timeout -k 2s 55s bench/docker/run.sh shell --cpu "$CPU" -- python3 -IB bench/cross-language/text/text_attribution.py --cpu "$CPU" --rounds 3 --warmup 1 --samples 5`. Save the JSON on each run and use the fresh real cell and its unmodified C++ control for the paired comparison. Separate untimed preparation; do not launch the nine-language suite. Run the focused runtime domain/string tests and targeted sanitizer on the changed memory path. Record Zorn and C++ absolute times, paired ratios, growth counts and page faults; do not add diagnostic medians together or count an instrumentation change as a speedup.

## Required: optimize the shipped compiler or runtime
Apply AGENTS.md § Comparative benchmarks: the measurement is the starting line, not the deliverable. Build one real, generally applicable candidate in the shipped compiler, code generator, verifier-backed lowering or native target runtime on this case's hot path so ordinary unchanged programs benefit. The same agent who establishes the baseline owns this trial. Do NOT rewrite Zorn source (including benchmarks, examples, apps or Zorn libraries), change the algorithm/representation of the test program or tune the peer. Benchmark-only edits, running the same binary twice, disassembly by itself, adjusting inputs or the C++ control, or a recommendation for later do not satisfy this ticket. Keep the workload, C++ control, oracle, compiler flags, safety checks and timed scope fixed across the comparison.

1. Get an unchanged baseline on the same core/image. Locate a cost in the real execution path and state a falsifiable hypothesis (symbol, cost, expected effect). Implement the production diff in the claimed worktree; preserve the first failing trap, evaluation order, safepoints, checked bounds/overflow, borrow and ABI contracts. No benchmark-specific branch or delegating the Zorn work to C.
2. Exercise the changed behavior and its callers: run a focused correctness/regression test including the relevant edge case, then the short checked Zorn/C++ case before and after the patch. Record exact base/candidate revisions or recoverable patch, commands, oracle/checksum, absolute Zorn and C++ times, paired ratio/range, core and whole-command time. Use the existing <60 s command-to-JSON loop (target 3–10 s warm); no long qualification between edits.
3. Keep a safe measured win; `advance` (>=10% absolute and normalized, C++ control within 5%, disjoint paired ranges) warrants the next neighboring case/real app. `hold` rejects the candidate; it is NOT ticket completion. Do not merge a regression. Confirm a win on a different ordinary program exercising the same path. If a credible second mechanism exists after rejection, try it in production code and repeat. If no safe win remains, preserve the rejected diff/results in a recoverable handoff, state what failed and the next decision, and release open for the owner. Do not silently close a gap because it was measured or because the first idea failed. Normal `done` needs an integrated production change with passing correctness tests and reproducible benefit; a negative-only close requires the owner's explicit decision. Never manufacture a win on a case already at parity.

## Log
- 2026-12-08T14:19:11Z [omp-perf-audit] created
- 2026-12-08T14:19:12Z [swarm/claude] claimed (ttl=30m)
- 2026-12-08T14:19:27Z [swarm/claude] heartbeat (ttl=2h)
- 2026-12-08T14:20:12Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T14:21:12Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T14:22:12Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T14:23:12Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T14:24:12Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T14:25:12Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T14:26:12Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T14:27:12Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T14:28:08Z [swarm/claude] heartbeat (ttl=90m)
- 2026-12-08T14:28:08Z [swarm/claude] note: Checkpoint: branch agent/tk-ecb580 (uncommitted). agent_host.c gained diagnostic modes fresh/fresh-timed/retained/validate-only/copy-only/copy-fresh (validate op only; default output unchanged); text/text_attribution.py drives them + C++ control; test_text.py TextAttributionCheckTests/TextAttributionTests pass in container. Run 1 (CPU 4, 5x15): 256 KiB valid ASCII fresh 171.7 us vs retained 14.1 us; growth calls 115 us, destroy 4.5 us, 135 vs 0 minor faults; validate-only 10.6, warm copy 4.4. Next: rerun with copy-fresh, document in README.
- 2026-12-08T14:28:12Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T14:29:12Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T14:30:12Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T14:30:58Z [swarm/claude] done: Implemented in a409de5, 26c1447, 00a176e on main. Attribution (attribution-run.json, CPU 4, 5x15): 256 KiB valid ASCII fresh 206.3 us; same-invocation 15 growth calls 135.1 (66%), destroy 5.3 (3%), rest 62.6 (31%); retained capacity 17.7; validate-only 12.5; warm copy 5.3; one fresh 256 KiB block filled 104.9 (65 faults); minor faults 135 fresh vs 0 retained. Growth cost is mostly first-touch faults plus mmap/munmap per domain block. Multilingual: validation 117 of 293 us. 4 KiB C++ control unstable (spread up to 1.35), so order of magnitude only. Checks: test_text.py TextAttributionCheckTests+TextAttributionTests in container (6 OK), text_attribution.py in container 3 runs, agent.py smoke, gcc/clang -Werror host build. Skipped: nine-language text qualification.
- 2026-12-08T15:05:30Z [omp-perf-planning] updated
- 2026-12-08T15:05:30Z [omp-perf-planning] reopen: Owner requires the measuring agent to implement and test the language improvement. Historical attribution is complete; the confirmed allocation hot path now needs a native runtime candidate on the unchanged fresh String workload. No duplicate ticket or dependent work is blocked.
- 2026-12-08T15:09:28Z [omp-perf-planning] updated
