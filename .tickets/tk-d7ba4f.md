---
id: tk-d7ba4f
type: improvement
status: open
priority: medium
title: Add Linux perf_event_open hardware PMU counters to bench_host and cross-language runner
created_at: 2026-12-06T18:17:01Z
updated_at: 2026-12-06T23:06:39Z
created_by: agent
tags: benchmark, perf, hardware-counters
depends_on:
---

Extend bench/harness/bench_host.c (which already reads user cycles in guard mode) and bench/cross-language/run.py to collect thread-scoped hardware PMU counters during timed step/ref runs when permitted by perf_event_paranoid.

Metrics to record (null when unavailable on restricted kernels/VMs):
- Instructions retired, CPU cycles, IPC
- Conditional branches and branch mispredictions
- L1D cache loads/misses and LLC misses
- Verify zero counter-read overhead inside the inner timed loop (read once before and once after each batch).

## Container verification
Run `bench/docker/run.sh test` (zero skips) and the affected workload via `bench/docker/run.sh --cpu N -- COMMAND ...`. Build and run agentlang and all comparison languages in that same container. Add missing SDKs and dependencies to `bench/docker/Dockerfile` in this ticket, not to the host. Pass `--pmu` and report counter availability explicitly.

## Log
- 2026-12-06T18:17:01Z [agent] created
- 2026-12-06T23:06:39Z [codex] updated
