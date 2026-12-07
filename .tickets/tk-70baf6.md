---
id: tk-70baf6
type: task
status: done
priority: medium
title: Port AWFY DeltaBlue macro-benchmark (incremental constraint solver) across languages
created_at: 2026-12-06T18:17:01Z
updated_at: 2026-12-07T08:09:14Z
created_by: agent
tags: benchmark, awfy, cross-language
depends_on:
---

Port the Are We Fast Yet? DeltaBlue macro-benchmark (chainTest and projectionTest incremental constraint solver, verified oracle outputs) into bench/cross-language/.

Requirements:
- Preserve the full constraint graph, strength propagation, planner, and scale/edit/equality constraint polymorphism using Arena<T>, Handle<T>, Seq<T>, and PayloadEnum.
- Compare against upstream C++, Rust, Java, Go, Node.js, and Python across multiple problem sizes (100, 500, 1000).

## Container verification
Run `bench/docker/run.sh test` (zero skips) and the affected workload via `bench/docker/run.sh --cpu N -- COMMAND ...`. Build and run agentlang and all comparison languages in that same container. Add missing SDKs and dependencies to `bench/docker/Dockerfile` in this ticket, not to the host.

## Log
- 2026-12-06T18:17:01Z [agent] created
- 2026-12-06T19:45:00Z [agent] updated
- 2026-12-06T19:55:59Z [agent] updated
- 2026-12-06T23:06:39Z [codex] updated
- 2026-12-07T05:36:56Z [swarm/agy] claimed (ttl=30m)
- 2026-12-07T05:37:56Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-07T05:38:56Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-07T05:39:56Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-07T05:40:56Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-07T05:41:56Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-07T05:42:56Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-07T05:43:56Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-07T05:44:56Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-07T05:45:56Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-07T05:46:56Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-07T05:47:56Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-07T05:48:56Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-07T05:49:56Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-07T05:50:56Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-07T05:51:56Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-07T05:52:56Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-07T05:53:56Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-07T05:54:56Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-07T05:55:56Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-07T05:56:56Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-07T05:57:56Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-07T05:58:56Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-07T05:59:56Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-07T06:00:56Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-07T06:01:56Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-07T06:02:56Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-07T06:03:56Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-07T06:04:56Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-07T06:05:56Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-07T06:06:56Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-07T06:07:56Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-07T06:08:56Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-07T06:09:56Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-07T06:10:56Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-07T06:11:56Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-07T06:12:56Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-07T06:13:56Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-07T06:14:56Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-07T06:15:56Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-07T06:16:56Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-07T06:17:56Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-07T06:18:56Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-07T06:19:56Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-07T06:20:56Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-07T06:21:56Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-07T06:22:56Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-07T06:23:56Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-07T06:24:56Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-07T06:25:56Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-07T06:26:56Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-07T06:27:56Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-07T06:28:56Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-07T06:29:56Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-07T06:30:56Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-07T06:31:56Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-07T06:32:56Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-07T06:33:56Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-07T06:34:56Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-07T06:35:56Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-07T06:36:56Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-07T06:37:56Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-07T06:38:56Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-07T06:39:56Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-07T06:40:56Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-07T06:41:56Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-07T06:42:56Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-07T06:43:56Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-07T06:44:56Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-07T06:45:56Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-07T06:46:56Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-07T06:47:56Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-07T06:48:56Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-07T06:49:56Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-07T06:50:56Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-07T06:51:56Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-07T06:52:56Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-07T06:53:56Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-07T06:54:56Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-07T06:55:56Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-07T06:56:56Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-07T06:57:39Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-07T06:57:39Z [agent] release: Swarm stopped before completion. Inspect the worker log and registered branch.
- 2026-12-07T07:52:40Z [release-maintainer] claimed (ttl=6h)
- 2026-12-07T08:09:14Z [release-maintainer] done: Integrated on main in b084d39. DeltaBlue matched its oracles at sizes 100, 500 and 1000. All 124 benchmark tests passed with no skips.
