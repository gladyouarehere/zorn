---
id: tk-bdebb2
type: task
status: done
priority: medium
title: Measure high-resolution frame pacing, copies and stalls during a live edit
created_at: 2026-12-07T04:04:13Z
updated_at: 2026-12-08T04:23:50Z
created_by: codex
model: openai-codex/gpt-6.2-astra
tags: live-edit-loop, frame-scale
depends_on: tk-cac451, tk-915e6c
---

Qualify throughput separately from functional resolution support. Reuse the per-stage timestamps of tk-915e6c; distinguish host acceptance, provider presentation and an independently observed image.

## Owned Files
- bench/live-edit/frame-pacing.py and frame-pacing-tests.py (new)
- bench/LINUX-APPLICATIONS.md: frame-pacing protocol

## Acceptance Criteria
- Publish a fixed workload at 320×200, 1080p, native 4K and 8K with identical logical input; compare idle/no edit vs code edit and inspector off/on when available. Run with controlled refresh and record hardware/software render path, tick rate, target refresh and contention.
- Report successful distinct frames, p50/p95/p99/max intervals, missed deadlines at 60 Hz, backpressure, peak in-flight bytes, copies/bytes per frame and largest patch-time gap. Correct native pixels and uninterrupted input required. Low-resolution scaling does not count.
- Provide cheap smoke and separately scheduled high-resolution profiles. Record unsupported hardware, missing proof and missed targets explicitly, not as passing samples.

## Verification
- `python3 bench/live-edit/frame-pacing-tests.py`
- `python3 bench/live-edit/frame-pacing.py --profile smoke`
- `python3 bench/live-edit/frame-pacing.py --profile native-4k-8k`

## Log
- 2026-12-07T04:04:13Z [codex] created
- 2026-12-08T04:15:55Z [swarm/omp] claimed (ttl=30m)
- 2026-12-08T04:16:55Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:17:55Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:18:55Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:19:55Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:20:55Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:21:55Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:22:55Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:23:50Z [swarm/omp] done: Integrated as 33d6c2f on main (both remotes). frame-pacing-tests.py passed; --profile smoke ran all four rows; --profile native-4k-8k verified native pixels and four XTest inputs in all 16 rows. Software Xvfb missed 60 Hz at 4K and 8K in every condition. Published counts and patch gaps checked against the scheduled JSON.
