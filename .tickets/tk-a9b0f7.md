---
id: tk-a9b0f7
type: task
status: open
priority: high
title: Port AWFY NBody benchmark (5-planet symplectic integrator) across languages
created_at: 2026-12-06T18:17:01Z
updated_at: 2026-12-06T23:06:38Z
created_by: agent
tags: benchmark, awfy, fp, cross-language
depends_on:
---

Port the Are We Fast Yet? NBody microkernel (5-body solar system gravitational simulation, verified oracle energy == -0.1690859889909308 at 250,000 steps) into bench/cross-language/.

Requirements:
- Use strict IEEE-754 f64 arithmetic with -ffp-contract=off across all native compilers (GCC, Clang, Rust, Zig) and compare against Java, Go, Node.js, and Python at multiple step counts (1,000, 25,000, 250,000).
- Verify energy within upstream tolerance (1e-12) before and after every batch; pass step count from runtime state to prevent folding.

## Container verification
Run `bench/docker/run.sh test` (zero skips) and the affected workload via `bench/docker/run.sh --cpu N -- COMMAND ...`. Build and run agentlang and all comparison languages in that same container. Add missing SDKs and dependencies to `bench/docker/Dockerfile` in this ticket, not to the host.

## Log
- 2026-12-06T18:17:01Z [agent] created
- 2026-12-06T19:45:03Z [agent] updated
- 2026-12-06T19:55:58Z [agent] updated
- 2026-12-06T23:06:38Z [codex] updated
