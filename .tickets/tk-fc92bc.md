---
id: tk-fc92bc
type: task
status: open
priority: medium
title: Get a representative C-parity overview in one sub-minute command and rank the gaps
created_at: 2026-12-08T14:34:11Z
updated_at: 2026-12-08T14:34:11Z
created_by: omp-perf-planning
model: openai-codex/gpt-6.2-astra
tags: performance, c-parity, fast-bench, reporting
depends_on: tk-c08607, tk-7c50a0, tk-52455d
---

Give an agent an overview without queuing twenty individual builds or running the qualification suite. Reuse the same focus engine/results, not a second timing implementation.

## Owned Files
bench/steady/focus.py, bench/docker/run.sh if needed for one container invocation, bench/test_report.py, bench/README.md. No changes to kernels, per-case oracles or release gates.

## Acceptance
- One documented opt-in `bench/docker/run.sh focus --cpu N -- --tour` runs a fixed, disclosed representative set: existing `calls` and `arrays`, plus `utf8-words` and `vm-dispatch`. One startup, shared build products where safe, serial timings on one core. The whole tour must complete in <60 s, target <=20 s warm, with the same outer ~55 s deadline and cleanup. Time from shell launch through final JSON including builds. Never silently omit a selected row, shorten validation, hide a timeout in a green report, or claim the tour is the entire catalog.
- Summarize the raw checked/C times, stable case identity, per-case median T(Zorn)/T(C), paired range and excess ns per comparable operation. Permit ranking already-saved compatible focus JSONs for ALL registered cases without rerunning anything; label cached measurements with their revision/date and settings, distinguish offline data from newly measured samples, reject conflicting baselines. Do not sum unlike units, average GCC/Clang or let a tiny kernel ratio stand for whole-language speed.
- Direct the agent to ONE next selector or real app on a measured gap; separate a ratio <=1 from convincing evidence it beats C (a range straddling 1 is inconclusive). Keep the existing advance/hold criteria for before/after. New cases must be runnable individually; tour is a promotion step, not an always-on CI gate.

## Verification
With the image prepared, externally time `timeout -k 2s 55s bench/docker/run.sh focus --cpu "$CPU" -- --tour`. Show all four validated rows and real elapsed time; test saved reports on both sides of parity, a noisy tie, a stale/incompatible report, missing row and global timeout. No full benchmark, release run or all-language build.

## Log
- 2026-12-08T14:34:11Z [omp-perf-planning] created
