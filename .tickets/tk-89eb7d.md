---
id: tk-89eb7d
type: task
status: done
priority: medium
title: Compare binary I/O and text processing across languages on a shared corpus
created_at: 2026-12-06T10:21:53Z
updated_at: 2026-12-07T12:41:18Z
created_by: release-review
tags: benchmark, linux, io, java, cross-language
depends_on:
---

Extend the cross-language benchmarks in bench/cross-language/ beyond small CPU kernels with the same byte-stream word counter and bounded HTTP/1.1 request-header parser across agentlang, C (GCC/Clang), C++, Rust, Go, Java (OpenJDK/HotSpot), JavaScript (Node.js/V8), Zig, LuaJIT, and Python.

Dataset and anti-cheating requirements:
- Generate small (64 KiB), medium (4 MiB), and large (64 MiB) deterministic inputs from a recorded seed, including empty lines, multibyte UTF-8 text (Latin, Greek, Cyrillic, CJK, emoji), invalid UTF-8 rejection cases where applicable, and an over-limit header rejection case.
- Enforce strict semantic equivalence across every language: identical UTF-8 validation rules, identical whitespace/tokenization rules, identical byte-for-byte sorted output (verified against an independent oracle SHA-256 digest), and no skipped validation or shortcut fast paths.
- Publish both cold end-to-end CLI runs (pre-built binary / JVM startup) and warm in-process parser runs separately so JIT runtimes (Java HotSpot, V8, LuaJIT) show their warmup curve alongside steady-state throughput.
- Report wall time (median, p95, min, max), throughput (MiB/s), peak RSS (KiB), raw samples, compiler/runtime flags, buffering strategy, and CPU/power conditions on a pinned CPU.

## Container verification
Run `bench/docker/run.sh test` (zero skips) and the affected workload via `bench/docker/run.sh --cpu N -- COMMAND ...`. Build and run agentlang and all comparison languages in that same container. Add missing SDKs and dependencies to `bench/docker/Dockerfile` in this ticket, not to the host. For disk measurements pass `--io-dir DIR` and use `/io-work`.

## Log
- 2026-12-06T10:21:53Z [release-review] created
- 2026-12-06T18:15:42Z [agent] updated
- 2026-12-06T19:45:00Z [agent] updated
- 2026-12-06T19:55:59Z [agent] updated
- 2026-12-06T23:06:39Z [codex] updated
- 2026-12-07T05:07:56Z [swarm/claude] claimed (ttl=30m)
- 2026-12-07T05:08:27Z [agent] release: Swarm stopped before completion. Inspect the worker log and registered branch.
- 2026-12-07T11:17:31Z [swarm/codex] claimed (ttl=30m)
- 2026-12-07T11:18:31Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T11:19:31Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T11:20:31Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T11:21:31Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T11:22:31Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T11:23:31Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T11:24:31Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T11:25:31Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T11:26:31Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T11:27:31Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T11:28:31Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T11:28:45Z [swarm/codex] note: Implemented the seeded 64 KiB, 4 MiB, and 64 MiB word-count and HTTP matrix under bench/cross-language/stream. The parser follows DESIGN.md §10.6.21 for complete in-limit frames; the benchmark wrapper rejects greater-than-8192-byte frames by their length and maps all incomplete in-limit frames to invalid. Verification commands are bench/docker/run.sh test and bench/docker/run.sh --cpu 12 --io-dir DIR -- python3 -IB bench/cross-language/stream_bench.py --cpu 12. The adapter matrix smoke test is running.
- 2026-12-07T11:29:31Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T11:30:31Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T11:31:31Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T11:32:31Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T11:33:31Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T11:34:31Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T11:34:51Z [swarm/codex] note: Implementation commit 7f90241 is pushed. The targeted container test passed all 11 adapters for both workloads and all malformed-input vectors. The full zero-skip container suite and the CPU 12 reference run with all sizes, 11 cold rounds, 5 warmup iterations and 7 warm samples are in progress.
- 2026-12-07T11:35:31Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T11:36:31Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T11:37:31Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T11:38:31Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T11:39:31Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T11:40:31Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T11:41:31Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T11:42:31Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T11:43:31Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T11:44:31Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T11:45:31Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T11:46:31Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T11:47:31Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T11:48:31Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T11:49:31Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T11:50:31Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T11:51:31Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T11:52:31Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T11:53:31Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T11:54:31Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T11:55:31Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T11:56:31Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T11:57:31Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T11:58:31Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T11:59:31Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T12:00:31Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T12:01:31Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T12:02:31Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T12:03:31Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T12:04:31Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T12:05:31Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T12:05:56Z [swarm/codex] note: Pinned reference run passed all 726 cold samples and 792 in-process iterations across six cases and 11 adapters, plus all rejection vectors. The full report and methodology are pushed in b3444af. The full bench/docker/run.sh test suite is still running.
- 2026-12-07T12:06:31Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T12:07:31Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T12:08:31Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T12:09:31Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T12:10:31Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T12:11:31Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T12:12:31Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T12:13:31Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T12:14:31Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T12:15:31Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T12:16:31Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T12:17:31Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T12:18:31Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T12:19:32Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T12:20:32Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T12:21:32Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T12:22:32Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T12:23:32Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T12:24:32Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T12:25:32Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T12:26:32Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T12:27:32Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T12:28:32Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T12:29:32Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T12:30:32Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T12:31:32Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T12:32:32Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T12:33:32Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T12:34:32Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T12:35:32Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T12:36:32Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T12:37:32Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T12:38:32Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T12:39:32Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T12:40:32Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T12:41:18Z [swarm/codex] done: Integrated in 3e09ed2. bench/docker/run.sh test passed 136 tests with zero skips, and the 11-adapter stream check passed on the merged revision. The pinned CPU 12 run matched all 726 cold and 792 in-process results with the oracle. Raw results published in b3444af.
