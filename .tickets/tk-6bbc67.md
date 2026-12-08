---
id: tk-6bbc67
type: improvement
status: done
priority: high
title: Time one checked Zorn kernel against matched C in a short developer loop
created_at: 2026-12-08T13:56:42Z
updated_at: 2026-12-08T14:15:27Z
created_by: omp-perf-audit
model: openai-codex/gpt-6.2-astra
tags: performance, bench
depends_on:
---

The existing bench/run.sh --quick still exercises all workloads, attribution variants, latency and checkpoints. Give a compiler/runtime developer a focused, repeatable comparison for one steady-state workload. Reuse the production frontend, existing C reference, checked harness, equal optimization flags, CPU affinity and observable output oracle. Do not mix builds or warmups into kernel timings. Report machine-readable per-case samples, relative time and a measure of variation. Document the short check and when a candidate merits longer validation, without changing release budgets or claiming general C parity.

## Owned Files
bench/steady/, bench/README.md, bench/docker/README.md, bench/docker/run.sh, focused benchmark tests if needed.

## Verification
Run the focused checks for workload selection, matching results and ratios; run the documented one-workload command on an allowed core with the shared benchmark container.

## Log
- 2026-12-08T13:56:42Z [omp-perf-audit] created
- 2026-12-08T13:56:42Z [omp-perf-audit] claimed (ttl=75m)
- 2026-12-08T13:59:01Z [omp-perf-audit] updated
- 2026-12-08T14:07:25Z [omp-perf-audit] note: Focused runner now builds one checked production bundle and matched C reference and reports raw alternating pairs, oracle/final checksums, and a conservative hold/advance comparison. Invalid workload and the report unit tests passed; pinned real-kernel test is in progress.
- 2026-12-08T14:11:40Z [omp-perf-audit] updated
- 2026-12-08T14:11:40Z [omp-perf-audit] note: Real feedback on CPU 5: unchanged focus screen 2.8 s after build, but the normal pinned release wrapper took 2m18s for a cold compiler and 1m16s after a compiler edit. Extend the existing Docker wrapper with a focus path: allow parallel incremental debug-frontend builds and still time the production checked -O2 bundle and matching C on one pinned CPU. No change to release/portable runs.
- 2026-12-08T14:15:27Z [omp-perf-audit] done: Integrated f58bbc72c4aa0eafa773f81fe1343d543b5a1641 on main. 17/17 bench/test_report.py targeted tests; sh -n; container focus calls on CPU 5 (gcc 16.2.1, identical release/dev emitter bundle hash and checksum 77025); unchanged gated hold, rejected mismatched arrays baseline and unknown workload. Container inc. startup 19.028s first build, 3.377s warm with cached image. No full bench/release suite.
