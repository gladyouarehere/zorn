---
id: tk-86ac5b
type: task
status: done
priority: medium
title: Run the root sanitizer gate after managed verifier reuse
created_at: 2026-12-08T08:47:58Z
updated_at: 2026-12-08T09:47:00Z
created_by: swarm/omp
depends_on: tk-a486d1
---

## Acceptance Criteria
- On a revision containing the integrated tk-a486d1, run the complete root ASan/UBSan gate without skips or sanitizer findings. Record the revision and result; investigate or file failures.
## Verification
- `make asan`

## Log
- 2026-12-08T08:47:58Z [swarm/omp] created
- 2026-12-08T09:00:27Z [swarm/omp] claimed (ttl=30m)
- 2026-12-08T09:01:27Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T09:01:47Z [swarm/omp] heartbeat (ttl=2h)
- 2026-12-08T09:01:47Z [swarm/omp] note: Starting root make asan at 95c803400b887f5f586f59f66c324118e68f2bf0, which contains integrated prerequisite fc2d5907b935afa496372bf9cb2795a8aaddbe57.
- 2026-12-08T09:02:27Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T09:03:27Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T09:04:27Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T09:05:27Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T09:06:27Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T09:07:27Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T09:08:27Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T09:09:27Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T09:10:27Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T09:11:27Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T09:12:27Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T09:13:27Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T09:14:27Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T09:15:27Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T09:16:27Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T09:17:27Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T09:18:27Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T09:19:27Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T09:20:27Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T09:21:27Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T09:22:27Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T09:23:27Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T09:24:27Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T09:25:27Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T09:26:27Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T09:27:27Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T09:28:27Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T09:29:27Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T09:30:27Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T09:31:27Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T09:32:27Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T09:33:27Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T09:34:27Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T09:35:27Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T09:36:27Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T09:37:27Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T09:38:27Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T09:39:27Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T09:40:27Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T09:41:27Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T09:42:27Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T09:43:27Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T09:44:27Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T09:45:27Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T09:46:10Z [swarm/omp] note: Root make asan at 95c803400b887f5f586f59f66c324118e68f2bf0: runtime ASan/UBSan tests and fuzz seed replay passed, but test_rpc skipped its foreign-uid case (requires root); sanitizer E2E reported 10 passed, 0 failed, 0 skipped. The final bench harness failed to link: bench/harness/tests/run.py omits runtime/src/capture.c, leaving zorn_capture_active/begin/end undefined. No sanitizer finding was emitted. Investigating the skip and filing or identifying the unrelated harness bug.
- 2026-12-08T09:46:27Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T09:47:00Z [swarm/omp] done: Root make asan at 95c803400b887f5f586f59f66c324118e68f2bf0 failed: benchmark harness linking omitted the capture runtime (tk-1c04b2); its checks did not execute. Runtime sanitizer tests and fuzz seed replay passed, except the foreign-uid RPC case skipped without root. The sanitizer E2E runner reported 10 passed, 0 failed, 0 skipped. No sanitizer findings were reported.
