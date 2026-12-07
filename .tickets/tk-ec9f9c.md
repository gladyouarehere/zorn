---
id: tk-ec9f9c
type: task
status: done
priority: high
title: Add discrete-event simulation and ECS (Entity-Component-System) benchmark across languages
created_at: 2026-12-06T18:19:41Z
updated_at: 2026-12-07T05:03:15Z
created_by: agent
tags: benchmark, ecs, arena, cross-language
depends_on:
---

Benchmark agentlang's core living-simulation workload: a 100k to 1M entity ECS and discrete-event simulation exercising generational Arena<T> allocation, handle validation, free-list churn, and tick-by-tick component sweeps.

Requirements:
- Compare agentlang (GCC and Clang) against C, C++, Rust, Java (OpenJDK/HotSpot), Go, Zig, and C#/.NET on frame time (median, p95, p99.9 max tick jitter) and peak memory.
- Verify deterministic world-state checksum after N ticks across all implementations with zero stale-handle shortcuts.

## Container verification
Run `bench/docker/run.sh test` (zero skips) and the affected workload via `bench/docker/run.sh --cpu N -- COMMAND ...`. Build and run agentlang and all comparison languages in that same container. Add missing SDKs and dependencies to `bench/docker/Dockerfile` in this ticket, not to the host.

## Log
- 2026-12-06T18:19:41Z [agent] created
- 2026-12-06T19:45:00Z [agent] updated
- 2026-12-06T19:45:03Z [agent] updated
- 2026-12-06T19:55:58Z [agent] updated
- 2026-12-06T19:55:59Z [agent] updated
- 2026-12-06T23:06:39Z [codex] updated
- 2026-12-07T04:42:18Z [swarm/codex] claimed (ttl=30m)
- 2026-12-07T04:43:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T04:44:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T04:45:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T04:46:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T04:47:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T04:48:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T04:49:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T04:50:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T04:51:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T04:52:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T04:53:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T04:54:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T04:55:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T04:56:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T04:57:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T04:58:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T04:59:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T05:00:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T05:01:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T05:02:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T05:03:15Z [agent] done: db810207bee3 Added a checked generational ECS and discrete-event benchmark for agentlang (GCC and Clang), C (GCC and Clang), C++, Rust, OpenJDK HotSpot, Go, Zig, and C#/.NET. The runner reports per-tick median, p95, p99.9, maximum, jitter, and process peak RSS. Brought in the shared upstream Docker runner for this worktree and added the .NET SDK, reference pack, and GNU time to the image. bench/docker/run.sh test passed in this worktree (3 tests, zero skips). The full comparison via bench/docker/run.sh --cpu 5 matched independent checksums after 1,256 ticks for all ten variants at 100,000 (c3c39d92e60c7130) and 1,000,000 (9be7deee38f37ef5) entities in both rounds. The reference measurements are in bench/cross-language/ecs/README.md. Supplementary testing on origin/main snapshot 599e018 ran 112 tests with zero skips and one unrelated HTTP benchmark error (invalid project libraries[0] path), reproduced in the original upstream Docker image.
- 2026-12-07T05:03:15Z [swarm/codex] heartbeat (ttl=30m)
