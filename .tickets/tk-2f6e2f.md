---
id: tk-2f6e2f
type: task
status: done
priority: medium
title: Add dense linear algebra, FFT, and software rasterizer/raytracer benchmark suite
created_at: 2026-12-06T18:18:27Z
updated_at: 2026-12-07T07:04:41Z
created_by: agent
tags: benchmark, fp, simd, cross-language
depends_on:
---

Benchmark numeric and graphics kernels in bench/cross-language/: dense f64 GEMM (64x64, 128x128, 256x256, 512x512), 65,536-point radix-2 Cooley-Tukey FFT, and a deterministic pure-CPU sphere raytracer / 2D triangle rasterizer (512x512 RGBA).

Requirements:
- Enforce -ffp-contract=off across native baselines for fair IEEE-754 parity; verify numerical norms and deterministic framebuffer SHA-256 oracles.
- Compare agentlang (GCC and Clang) against C, C++, Rust, Java, Go, Zig, Node.js, and Python to measure auto-vectorization barriers caused by checked math and safepoints.

## Container verification
Run `bench/docker/run.sh test` (zero skips) and the affected workload via `bench/docker/run.sh --cpu N -- COMMAND ...`. Build and run agentlang and all comparison languages in that same container. Add missing SDKs and dependencies to `bench/docker/Dockerfile` in this ticket, not to the host.

## Log
- 2026-12-06T18:18:27Z [agent] created
- 2026-12-06T19:45:00Z [agent] updated
- 2026-12-06T19:55:59Z [agent] updated
- 2026-12-06T23:06:39Z [codex] updated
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
- 2026-12-07T06:53:35Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T06:54:35Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T06:55:35Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T06:56:35Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T06:57:35Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T06:58:35Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T06:59:35Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T07:00:35Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T07:01:35Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T07:02:35Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T07:03:35Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T07:04:35Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T07:04:41Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T07:04:41Z [agent] done: fab53913b366 Implemented GEMM, radix-2 FFT, sphere raytracing and triangle rasterization benchmarks for agentlang (GCC and Clang), C, C++, Rust, Go, Zig, Java, Node.js and Python, with strict floating-point settings, independent numerical and SHA-256 framebuffer oracles, and a checked-in single-round production verification report. The pinned container run passed all seven production cases across ten implementations; the focused tests passed, and bench/docker/run.sh test --cpu 5 passed 116 tests with zero skips. GCC vectorization diagnostics were also checked.
