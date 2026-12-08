---
id: tk-2bd77f
type: task
status: done
priority: medium
title: Compare the sandbox renderer with a matched C implementation
created_at: 2026-12-07T22:51:11Z
updated_at: 2026-12-08T08:54:25Z
created_by: claude
tags: sandbox-showcase, benchmark
depends_on: tk-dc4d07
---

Native game performance and live-authoring speed are reported as two separate numbers. A C implementation of the same rasterizer and the same fixed scene serves as the performance control. It does not compete on live editing.

## Scope
- A C17 renderer in bench/sandbox/reference/ that matches examples/sandbox/render/ operation for operation: same internal resolution, scene, camera path and fixed time steps.
- Frame checksums must match the Zorn frames before any timing counts; a mismatch fails the comparison.
- Measure at 320×180, 640×360, 1280×720 and 1920×1080, with the CPU pinned:
  - uncapped frame throughput;
  - real-time frame times (p50, p95, p99, max);
  - RSS.
- Build both sides with gcc and with clang, as bench/cross-language does.
- Follow bench/docker/README.md: build and measure both sides in the same container on the same CPU.

## Owned Files
- bench/sandbox/reference/
- bench/sandbox/compare.py and bench/sandbox/test_compare.py
- bench/docker/Dockerfile, only if a missing tool must be added

## Acceptance Criteria
- Checksums match along the whole camera path at every resolution.
- The report stores commands, revisions, host metadata, warmups, raw samples and limitations.
- Disabled checks or skipped work on either side invalidate the run.
- `bench/docker/run.sh test` passes with the new tests and no skips.

## Verification
- `python3 -m unittest bench/sandbox/test_compare.py`
- `bench/docker/run.sh test`
- `bench/docker/run.sh --cpu 5 -- python3 bench/sandbox/compare.py --profile matched`

Keep the sandbox original: no names, assets, levels or look of an existing game. New language or platform features need a DESIGN.md §11 amendment that passes §2.3; record any ambiguity with `agenticket comment` on this ticket.

## Log
- 2026-12-07T22:51:11Z [claude] created
- 2026-12-08T00:51:34Z [claude] updated
- 2026-12-08T05:27:05Z [swarm/omp] claimed (ttl=30m)
- 2026-12-08T05:27:42Z [swarm/omp] heartbeat (ttl=45m)
- 2026-12-08T05:28:05Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:29:05Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:30:05Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:30:05Z [swarm/omp] note: The owned sandbox tests are outside the container wrapper’s existing bench/cross-language-only discovery. I will add one test-discovery line in bench/docker/run.sh so the required container test command executes them and still rejects skips.
- 2026-12-08T05:31:05Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:32:05Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:33:05Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:34:05Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:35:05Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:36:05Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:37:05Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:38:05Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:39:05Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:40:05Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:41:05Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:42:05Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:43:05Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:43:23Z [swarm/omp] heartbeat (ttl=45m)
- 2026-12-08T05:44:05Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:45:05Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:46:05Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:47:05Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:48:05Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:49:05Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:50:05Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:51:05Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:52:05Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:53:05Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:54:05Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:55:05Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:55:38Z [swarm/omp] note: Release integration now includes sandbox picking. The comparison derives the unchanged renderer and world functions from that revision; its headless timing excludes window presentation, input, and picking metadata on both sides, and reports those limits.
- 2026-12-08T05:56:05Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:57:05Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:58:05Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:59:05Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:00:05Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:01:05Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:02:05Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:03:05Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:04:00Z [swarm/omp] note: Container suite hits an unrelated pre-existing locked-build failure: bench/latency/Cargo.lock is stale for zorn-bench-scaling. Reproduced the exact compiler-scaling test independently and filed tk-44e6d6. This ticket must not claim the no-skips suite passes until that is fixed.
- 2026-12-08T06:04:05Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:04:07Z [swarm/omp] updated
- 2026-12-08T06:05:05Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:06:05Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:07:05Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:08:05Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:09:05Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:10:05Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:11:05Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:12:05Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:13:05Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:14:05Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:15:05Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:15:40Z [swarm/omp] note: Integrated benchmark and captured report in 5398ac6bfb41ef33b5d52c0efae9d80484d17c1c on main. The pinned container matched all 64 frames at each of four resolutions under gcc and clang, then recorded warmups, raw paced frame times, throughput, and independent process RSS in bench/sandbox/reference/matched-report.json. Sandbox unit tests pass on host and in the container. `bench/docker/run.sh test` remains blocked by tk-44e6d6: locked offline bench/latency helper build rejects its stale Cargo.lock; the suite was stopped after that failure and must be rerun after the fix.
- 2026-12-08T06:16:05Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:16:22Z [swarm/omp] release: Implementation and report integrated as 5398ac6; awaiting tk-44e6d6 before rerunning the required no-skips container suite.
- 2026-12-08T07:18:10Z [swarm/omp] note: The original lockfile repair is integrated as 4702a317. The full 240-test container run then found sandbox discovery import failures introduced by combined test discovery; the fix is integrated as eb4342e under tk-5ba5fd, and that ticket is running the full no-skips gate. tk-44e6d6 remains open pending that gate.
- 2026-12-08T08:49:22Z [swarm/omp] note: Prerequisite evidence: lockfile fix 4702a317 and discovery fix eb4342e are integrated; the independently completed bench/docker/run.sh test passed on 131701b43d8df22091fc4649959fe26ab7e115eb (264 tests, zero skips; log build/tk-5ba5fd-container-gate.log in work-tk-5ba5fd-omp). tk-44e6d6 now additionally tracks a future gate after unrelated tk-a486d1; that future gate is not an implementation prerequisite of this sandbox comparison. Restoring this ticket’s original dependency on tk-dc4d07.
- 2026-12-08T08:49:22Z [swarm/omp] updated
- 2026-12-08T08:49:22Z [swarm/omp] claimed (ttl=45m)
- 2026-12-08T08:50:28Z [swarm/omp] done: Implemented and integrated as 5398ac6bfb41ef33b5d52c0efae9d80484d17c1c. python3 -m unittest bench/sandbox/test_compare.py passed; 20 current sandbox tests passed. bench/docker/run.sh test passed at 131701b43d8df22091fc4649959fe26ab7e115eb: 264 tests, zero skips (independent completed gate, log work-tk-5ba5fd-omp/build/tk-5ba5fd-container-gate.log). The pinned matched profile completed on CPU 5 with all 64 frames matching at each resolution under gcc and clang; raw report bench/sandbox/reference/matched-report.json. No required runs skipped; no skipped-run follow-up ticket needed.
- 2026-12-08T08:54:25Z [swarm/omp] note: Publication: the pinned comparison and the independent 264-test, zero-skip container gate are recorded above; no required runs were skipped.
