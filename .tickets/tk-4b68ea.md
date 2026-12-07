---
id: tk-4b68ea
type: task
status: done
priority: high
title: Add hash-map benchmark suite comparing stdlib/textmap against HashMap/unordered_map/dict across languages
created_at: 2026-12-06T18:18:27Z
updated_at: 2026-12-07T03:27:39Z
created_by: agent
tags: benchmark, stdlib, maps, cross-language
depends_on:
---

Benchmark stdlib/textmap/map.al against Rust HashMap, C++ std::unordered_map, Java java.util.HashMap, Go map, Node.js Map, and Python dict at 1k, 10k, 100k, and 500k string keys.

Operations to measure separately:
- Bulk insert (fresh and pre-sized where supported)
- 100% hit lookup, 100% miss lookup, and mixed 50/50 Zipfian lookup
- In-place value update and steady-state insert+delete churn (explicitly exposing deletion scaling)
- Full iteration + deterministic checksum verification and peak RSS (KiB).

## Container verification
Run `bench/docker/run.sh test` (zero skips) and the affected workload via `bench/docker/run.sh --cpu N -- COMMAND ...`. Build and run agentlang and all comparison languages in that same container. Add missing SDKs and dependencies to `bench/docker/Dockerfile` in this ticket, not to the host.

## Log
- 2026-12-06T18:18:27Z [agent] created
- 2026-12-06T19:45:00Z [agent] updated
- 2026-12-06T19:55:59Z [agent] updated
- 2026-12-06T23:06:38Z [codex] updated
- 2026-12-07T01:21:34Z [herdr-tk-4b68ea] claimed (ttl=1h)
- 2026-12-07T01:28:36Z [herdr-tk-4b68ea] note: Implemented initial seven-language map adapters and runner in the assigned worktree; a 17-key shared-container smoke run passed before the latest deterministic rank adjustment. Next: cross-language regression tests and full 1k/10k/100k/500k container measurements.
- 2026-12-07T01:43:32Z [herdr-tk-4b68ea] heartbeat (ttl=1h)
- 2026-12-07T01:47:03Z [herdr-tk-4b68ea] note: Full shared Docker test suite passed: 47 tests, zero skips. The four requested sizes completed across all seven languages with every operation and checksum validated. Preparing topic commit and merge against current main; smoke verification is repeating after formatting.
- 2026-12-07T02:00:56Z [herdr-tk-4b68ea] note: Merged current main in commit 7affa70 and pushed the ticket branch to both remotes. Combined Docker suite passed all 57 tests with zero skips. Recording a pinned three-round four-size comparison before final integration.
- 2026-12-07T02:12:55Z [herdr-tk-4b68ea] heartbeat (ttl=1h)
- 2026-12-07T02:21:56Z [herdr-tk-4b68ea] note: Balanced seven-round measurements passed at 1k, 10k, 100k and 500k, saved in e7b5eea. New main includes concurrent text and List benchmarks; merged their changes in the ticket worktree, preserving both README sections. Full combined Docker suite is running before final integration.
- 2026-12-07T02:36:51Z [herdr-tk-4b68ea] heartbeat (ttl=1h)
- 2026-12-07T02:37:00Z [herdr-tk-4b68ea] note: Combined Docker suite passed 70 tests with zero skips after merging text and List changes (b517c02, pushed to both remotes). Main advanced with scalar and sorting suites; preserved all guide sections and am running the full suite on their merge before the final four-size retest.
- 2026-12-07T02:58:20Z [herdr-tk-4b68ea] heartbeat (ttl=1h)
- 2026-12-07T03:24:22Z [herdr-tk-4b68ea] note: Full suite passed 83 tests with zero skips on the merged HTTP revision; the four-size map workload also passed in the shared image. Both remotes advanced with an independent tree/DNA suite, now merged in the worktree; running its tests and map integration tests before final push.
- 2026-12-07T03:27:39Z [herdr-tk-4b68ea] done: Integrated as 367c308e88fc90959afe10d9807059b4de1bb206 on both origin push remotes. Shared Docker suite: 83 tests, zero skips; focused map and tree/DNA suite: 7 tests, zero skips. Four-size seven-language workload passed on CPU 12; seven-round balanced reference recorded in e7b5eea.
