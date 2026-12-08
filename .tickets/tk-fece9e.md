---
id: tk-fece9e
type: task
status: done
priority: medium
title: Measure production live-edit phases without a parallel microbenchmark
created_at: 2026-12-08T05:38:54Z
updated_at: 2026-12-08T06:30:00Z
created_by: swarm/omp
tags: live-edit-loop, benchmark
depends_on:
---

The tk-de0a6c scaling runs cannot decompose a production zorn patch or managed submit: the local CLI currently returns only aggregate verification/build/submission and the managed path exposes only verify and submit round trips. The host does not expose isolated snapshot, migration and publication durations. See bench/live-edit/PROTOCOL.md and the archived evidence in the tk-de0a6c topic.

## Owned Files
- compiler/crates/zorn-cli/src/pipeline.rs and commands/patch.rs
- Relevant managed build/service code and runtime host timing observer
- Focused tests and bench/live-edit scaling output

## Acceptance Criteria
- Capture actual production verification, C generation, C compilation, snapshot clone, migration and publication intervals with a shared monotonic clock and precise, non-overlapping definitions compatible with bench/latency/OWNED.md. Report unavailable intervals for unreached phases, including traps and rollback.
- Preserve default CLI output, authorization and wire contracts. If a new field or protocol form is necessary, obtain the DESIGN.md amendment before changing it.
- Verify a real local patch and two-principal managed patch produce unchanged behavior and correlated timing evidence; cover a failed migration without attributing a commit. Do not substitute isolated microbenchmark timings for live measurements.

## Verification
- Focused zorn-cli tests for local/managed timing
- make -C runtime test
- python3 bench/live-edit/scale_run.py --profile smoke

## Log
- 2026-12-08T05:38:54Z [swarm/omp] created
- 2026-12-08T05:39:11Z [swarm/omp] updated
- 2026-12-08T05:56:36Z [swarm/omp] note: Prerequisite for the full phase decomposition in tk-de0a6c; its scaling benchmark and preserved evidence are integrated in 4a3f25a5a9a46a779f3052295155f4c37587b033.
- 2026-12-08T05:58:51Z [swarm/omp] claimed (ttl=30m)
- 2026-12-08T05:59:38Z [swarm/omp] heartbeat (ttl=45m)
- 2026-12-08T05:59:51Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:00:51Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:01:25Z [swarm/omp] note: The production builder owns the C-generation boundary (zorn-codegen-c/src/bundle.rs); this is a minimal shared touch outside the listed pipeline files. Timing stays opt-in and operator-side, without changing public CLI or wire envelopes or the managed sandbox's descriptor and filesystem isolation.
- 2026-12-08T06:01:51Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:02:51Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:03:51Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:04:51Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:05:51Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:06:51Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:07:51Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:08:51Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:09:51Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:10:51Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:11:12Z [swarm/omp] heartbeat (ttl=45m)
- 2026-12-08T06:11:51Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:12:51Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:13:51Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:14:51Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:15:51Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:16:51Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:17:51Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:18:51Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:19:00Z [swarm/omp] heartbeat (ttl=45m)
- 2026-12-08T06:19:51Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:20:51Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:21:51Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:22:51Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:23:51Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:24:51Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:25:51Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:26:51Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:27:51Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:28:51Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:29:51Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:30:00Z [swarm/omp] done: Integrated as f05d22d96fab08ae76eee431f4e0f090de597298. Passed runtime test; focused CLI and codegen phase tests; scaling tests; local and two-principal managed wire 2 smoke; two-principal managed wire 3 small-fixture run; targeted ASan/UBSan host phase test and strict clang compile.
