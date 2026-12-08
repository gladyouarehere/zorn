---
id: tk-2c6ff2
type: task
status: done
priority: medium
title: Add embedded B-tree / key-value storage engine and WAL recovery benchmark across languages
created_at: 2026-12-06T18:19:41Z
updated_at: 2026-12-08T04:34:27Z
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
- 2026-12-08T03:06:11Z [swarm/claude] claimed (ttl=30m)
- 2026-12-08T03:06:21Z [swarm/claude] heartbeat (ttl=2h)
- 2026-12-08T03:07:11Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T03:08:11Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T03:09:11Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T03:10:11Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T03:11:11Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T03:12:11Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T03:13:11Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T03:14:05Z [swarm/claude] note: Design question: the ticket asks for fsync/WAL throughput, but DESIGN.md §10.6.20 gives Zorn no fsync/fdatasync import (files are run-once, <=4096 B per call, no sync). Adding one is a platform feature needing a §11 amendment, outside a benchmark ticket. Choice: Zorn runs the in-memory phases and the buffered WAL (write + torn-tail recovery replay); the fdatasync group-commit tiers report Zorn as 'unsupported' with that reason, like sysio's 256-connection tier. A follow-up ticket requests a sync import. All other languages use fdatasync (Go via syscall.Fdatasync, Java force(false), Rust sync_data, Node fdatasyncSync).
- 2026-12-08T03:14:11Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T03:15:11Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T03:16:11Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T03:17:11Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T03:18:11Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T03:18:34Z [swarm/claude] heartbeat (ttl=2h)
- 2026-12-08T03:19:11Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T03:20:11Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T03:21:11Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T03:22:11Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T03:23:11Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T03:24:11Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T03:25:11Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T03:25:20Z [swarm/claude] heartbeat (ttl=3h)
- 2026-12-08T03:25:20Z [swarm/claude] note: Progress: branch agent/tk-2c6ff2 (worktree ../work-tk-2c6ff2) has btree.c reference, ports btree.cpp/.rs/.go/BTree.java/btree.js/btree.zorn (all match C check fields and WAL SHA-256), oracle.py with an independent Python B+ tree model, btree_bench.py, test_btree.py, README. Found: zorn_clock_now_ns advances in 1 ms steps (guard-published clock) -> Zorn latencies reported unsupported, Zorn throughput uses mean over rounds; filed tk-64463f. Zorn fdatasync tiers unsupported; filed tk-a346e1. Next: bench/docker/run.sh test (running), then container reference run with --io-dir.
- 2026-12-08T03:26:11Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T03:27:11Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T03:28:11Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T03:29:11Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T03:30:11Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T03:31:11Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T03:32:12Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T03:33:13Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T03:34:13Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T03:35:13Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T03:36:13Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T03:37:13Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T03:38:13Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T03:39:13Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T03:40:13Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T03:41:13Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T03:42:13Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T03:43:13Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T03:44:13Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T03:45:13Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T03:46:13Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T03:47:13Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T03:48:13Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T03:49:13Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T03:50:13Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T03:51:13Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T03:52:13Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T03:53:13Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T03:54:13Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T03:55:13Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T03:56:13Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T03:57:13Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T03:58:13Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T03:59:13Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T04:00:13Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T04:01:13Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T04:02:13Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T04:03:13Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T04:04:13Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T04:05:13Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T04:06:13Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T04:07:13Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T04:08:13Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T04:09:13Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T04:10:13Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T04:10:48Z [swarm/claude] heartbeat (ttl=2h)
- 2026-12-08T04:10:48Z [swarm/claude] note: Per owner rule change (AGENTS.md step 5, 26f16a9): stopped the full run.sh test (not a core area). Its partial log exposed a real bug: test_btree failed under one-process discovery because graph/oracle.py claims the module name 'oracle'; fixed in fadfc94 (load as btree_oracle). Targeted checks: bench/docker/run.sh --cpu 10 -- python3 -IB bench/cross-language/test_btree.py -v -> 10 tests OK, 0 skips, all 7 implementations. Reference run with --io-dir (btrfs) on CPU 10 in progress; host CPUs all ~100% busy.
- 2026-12-08T04:11:13Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T04:12:13Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T04:13:13Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T04:14:13Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T04:15:13Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T04:16:13Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T04:17:13Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T04:18:13Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T04:19:13Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T04:20:13Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T04:21:13Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T04:22:13Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T04:23:13Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T04:24:13Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T04:25:13Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T04:26:13Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T04:27:13Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T04:28:13Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T04:29:13Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T04:30:13Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T04:31:13Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T04:32:13Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T04:33:13Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T04:34:13Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T04:34:27Z [swarm/claude] done: Integrated in 7b8b6b3 (main). B+ tree KV + WAL benchmark: btree.c ref; C++, Rust, Go, Java, Node.js, Zorn ports; oracle.py (independent B+ tree model); btree_bench.py; test_btree.py; reference run btree-reference-run.json (btrfs --io-dir, CPU 10). Targeted checks per AGENTS.md step 5: bench/docker/run.sh --cpu 10 -- python3 -IB bench/cross-language/test_btree.py (10 OK, 0 skips, all 7 impls); bench/docker/run.sh --cpu 10 --io-dir DIR -- python3 -IB bench/cross-language/btree_bench.py --cpu 10 (all rounds match oracle and WAL SHA-256). Full run.sh test started before the rule change was stopped; it exposed an oracle module-name clash, fixed. Zorn fdatasync tiers unsupported (tk-a346e1); Zorn latencies unsupported, 1 ms clock (tk-64463f).
