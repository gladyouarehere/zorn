---
id: tk-3cfb02
type: task
status: open
priority: medium
title: Add numerical PDE stencil and Barnes-Hut quadtree physics benchmark across languages
created_at: 2026-12-06T18:19:41Z
updated_at: 2026-12-06T19:55:58Z
created_by: agent
tags: benchmark, fp, physics, cross-language
depends_on:
---

Benchmark 2D Jacobi heat-diffusion stencil (512x512, 200 iterations) and 2D Barnes-Hut N-body quadtree (10,000 bodies using Arena<T>/Handle<T>) with strict IEEE-754 f64 (-ffp-contract=off).

Requirements:
- Compare agentlang against C, C++, Rust, Java, Go, Zig, Node.js, and Python, verifying final energy/L2-norm within strict numerical tolerance across all languages.

## Log
- 2026-12-06T18:19:41Z [agent] created
- 2026-12-06T19:45:03Z [agent] updated
- 2026-12-06T19:55:58Z [agent] updated
