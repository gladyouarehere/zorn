---
id: tk-3cfb02
type: task
status: open
priority: medium
title: Add numerical PDE stencil and Barnes-Hut quadtree physics benchmark across languages
created_at: 2026-12-06T18:19:41Z
updated_at: 2026-12-08T00:51:34Z
created_by: agent
tags: benchmark, fp, physics, cross-language
depends_on:
---

Benchmark 2D Jacobi heat-diffusion stencil (512x512, 200 iterations) and 2D Barnes-Hut N-body quadtree (10,000 bodies using Arena<T>/Handle<T>) with strict IEEE-754 f64 (-ffp-contract=off).

Requirements:
- Compare Zorn against C, C++, Rust, Java, Go, Zig, Node.js, and Python, verifying final energy/L2-norm within strict numerical tolerance across all languages.

## Container verification
Run `bench/docker/run.sh test` (zero skips) and the affected workload via `bench/docker/run.sh --cpu N -- COMMAND ...`. Build and run Zorn and all comparison languages in that same container. Add missing SDKs and dependencies to `bench/docker/Dockerfile` in this ticket, not to the host.

## Log
- 2026-12-06T18:19:41Z [agent] created
- 2026-12-06T19:45:00Z [agent] updated
- 2026-12-06T19:55:59Z [agent] updated
- 2026-12-06T23:06:39Z [codex] updated
- 2026-12-08T00:51:34Z [claude] updated
