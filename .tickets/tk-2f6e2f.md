---
id: tk-2f6e2f
type: task
status: open
priority: medium
title: Add dense linear algebra, FFT, and software rasterizer/raytracer benchmark suite
created_at: 2026-12-06T18:18:27Z
updated_at: 2026-12-06T23:06:39Z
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
- 2026-12-06T19:45:03Z [agent] updated
- 2026-12-06T19:55:58Z [agent] updated
- 2026-12-06T23:06:39Z [codex] updated
