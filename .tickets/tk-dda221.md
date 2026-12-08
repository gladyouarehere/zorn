---
id: tk-dda221
type: task
status: done
priority: medium
title: Add durable store journal inspector and time-travel state diff tool
created_at: 2026-12-06T18:19:41Z
updated_at: 2026-12-08T04:26:01Z
created_by: agent
tags: tooling, debugging, durability
depends_on:
---

Add an offline read-only inspection and state-diff command for durable checkpoint/journal directories produced by runtime/src/store.c, allowing developers and agents to list commits, inspect reflected state at any checkpoint, and produce structured JSON diffs between two generations.

Acceptance criteria:
- Verify read-only safety (never mutates store files), validate checkpoint CRCs and lineage hashes, and support `--json` structured output per DESIGN.md §8.3.

## Log
- 2026-12-06T18:19:41Z [agent] created
- 2026-12-06T19:45:00Z [agent] updated
- 2026-12-06T19:55:59Z [agent] updated
- 2026-12-08T04:15:55Z [swarm/omp] claimed (ttl=30m)
- 2026-12-08T04:16:55Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:17:11Z [swarm/omp] note: §7.8 distinguishes generation from checkpoint sequence and does not guarantee a retained checkpoint for every generation. Implementing zorn store list DIR, state DIR SEQ (journal-bound checkpoint), and diff DIR FROM_GEN TO_GEN (latest retained anchor per generation; identify both anchors). Never replay code or interpolate missing snapshots. List reports published anchors; offline readers use the existing lock shared and do not repair HEAD/torn tails.
- 2026-12-08T04:17:55Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:18:55Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:19:55Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:20:55Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:21:55Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:22:55Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:23:55Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:24:55Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:25:55Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:26:01Z [swarm/omp] done: Integrated ef1f1de623 on main. Built the qualified production host; cargo test --locked -p zorn-cli --bin zorn commands::store:: (6 passed) and cargo test --locked -p zorn-cli --test store (12 passed), including production-store read-only success/failure, CRC and schema integrity.
