---
id: tk-2ffdb2
type: task
status: done
priority: medium
title: Add managed two-UID production boundary overhead benchmark
created_at: 2026-12-06T18:18:28Z
updated_at: 2026-12-07T06:53:31Z
created_by: agent
tags: benchmark, managed, security
depends_on:
---

Expand bench/managed_latency.py to quantify the exact overhead of the managed two-UID production boundary (both production host profile and ASan/UBSan host profile) relative to standalone host execution.

Metrics to report:
- RPC state/inspect/tick latency (p50/p95/p99), code-only and migrating patch commit latency, checkpoint write/restore latency, and process RSS.
- Automate comparison reporting in JSON so regressions in privilege-separated dispatch or artifact handoff are visible alongside standalone bench/run.sh.

## Log
- 2026-12-06T18:18:28Z [agent] created
- 2026-12-06T19:45:00Z [agent] updated
- 2026-12-06T19:55:59Z [agent] updated
- 2026-12-07T06:17:34Z [swarm/codex] claimed (ttl=30m)
- 2026-12-07T06:18:35Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T06:19:35Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T06:20:35Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T06:21:35Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T06:22:35Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T06:23:35Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T06:24:35Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T06:25:35Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T06:26:35Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T06:27:35Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T06:28:35Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T06:29:35Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T06:30:35Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T06:31:35Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T06:32:35Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T06:33:35Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T06:34:35Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T06:35:35Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T06:36:35Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T06:37:35Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T06:38:35Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T06:39:35Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T06:40:35Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T06:41:35Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T06:42:35Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T06:43:35Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T06:44:35Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T06:45:35Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T06:46:35Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T06:47:35Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T06:48:35Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T06:49:35Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T06:50:35Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T06:51:35Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T06:52:35Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T06:53:31Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T06:53:31Z [agent] done: eafcd6695924 Expanded the managed two-UID benchmark with matched standalone comparisons for RPC latency, code-only and migrating patch commits, checkpoint write and restore, and process RSS. Reports include raw samples, p50/p95/p99, deltas, ratios, executable identities, and explicit unavailability of managed manual tick. Verified both full default-sample production and ASan/UBSan benchmark runs, both 302-check managed gates, the standalone quick benchmark, five benchmark regression tests, and the existing report tests.
