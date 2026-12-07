---
id: tk-d7ba4f
type: improvement
status: done
priority: medium
title: Add Linux perf_event_open hardware PMU counters to bench_host and cross-language runner
created_at: 2026-12-06T18:17:01Z
updated_at: 2026-12-07T06:24:54Z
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
- 2026-12-07T05:49:38Z [swarm/codex] claimed (ttl=30m)
- 2026-12-07T05:50:38Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T05:51:38Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T05:52:38Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T05:53:38Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T05:54:38Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T05:55:38Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T05:56:38Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T05:57:38Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T05:58:38Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T05:59:38Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T06:00:38Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T06:01:38Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T06:02:38Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T06:03:38Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T06:04:38Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T06:05:38Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T06:06:38Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T06:07:38Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T06:08:38Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T06:09:38Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T06:10:38Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T06:11:38Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T06:12:38Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T06:13:38Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T06:14:38Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T06:15:38Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T06:16:38Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T06:17:38Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T06:18:38Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T06:19:38Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T06:20:38Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T06:21:38Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T06:22:38Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T06:23:38Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T06:24:38Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T06:24:54Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T06:24:54Z [agent] done: d9a2b9ce6d1b Added opt-in, thread-scoped Linux PMU counters to bench_host step/ref and the cross-language runner. Reports include raw and multiplex-scaled counts, IPC, and per-metric availability. Instrumented runs verified two reads per open counter per batch, both outside the timed interval, for 1 and 2,000 steps in both modes. Docker's default restrictions produced null metrics with the expected checksum. The full benchmark container suite passed 110 tests with zero skips. The Sieve workload passed in the same container on CPU 5 with --pmu on both the wrapper and runner across 27 variants and 27 balanced rounds. All eight metrics were available in all 297 native batches. Efficiency and low-power core probes returned null for L1D load misses and recorded the other metrics.
