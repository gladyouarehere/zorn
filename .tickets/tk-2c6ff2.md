---
id: tk-2c6ff2
type: task
status: open
priority: medium
title: Add embedded B-tree / key-value storage engine and WAL recovery benchmark across languages
created_at: 2026-12-06T18:19:41Z
updated_at: 2026-12-08T00:51:34Z
created_by: agent
tags: benchmark, storage, arena, io, cross-language
depends_on:
---

Benchmark an in-memory and WAL-backed B-tree key-value engine implemented with Arena<T>, Handle<T>, Bytes, and file I/O (100k inserts, point lookups, range scans, deletes, and crash-recovery replay).

Requirements:
- Compare Zorn against equivalent C, C++, Rust, Java (OpenJDK/HotSpot), Go, and Node.js implementations using identical page/node fanout, deterministic keys, and full range-scan digest verification.
- Measure ops/s, p95/p99 latency, fsync/WAL throughput, and peak RSS.

## Container verification
Run `bench/docker/run.sh test` (zero skips) and the affected workload via `bench/docker/run.sh --cpu N -- COMMAND ...`. Build and run Zorn and all comparison languages in that same container. Add missing SDKs and dependencies to `bench/docker/Dockerfile` in this ticket, not to the host. For disk measurements pass `--io-dir DIR` and use `/io-work`.

## Log
- 2026-12-06T18:19:41Z [agent] created
- 2026-12-06T19:45:00Z [agent] updated
- 2026-12-06T19:55:59Z [agent] updated
- 2026-12-06T23:06:39Z [codex] updated
- 2026-12-08T00:51:34Z [claude] updated
