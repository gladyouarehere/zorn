---
id: tk-ec9f9c
type: task
status: open
priority: high
title: Add discrete-event simulation and ECS (Entity-Component-System) benchmark across languages
created_at: 2026-12-06T18:19:41Z
updated_at: 2026-12-06T23:06:39Z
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
- 2026-12-06T19:45:03Z [agent] updated
- 2026-12-06T19:55:58Z [agent] updated
- 2026-12-06T23:06:39Z [codex] updated
