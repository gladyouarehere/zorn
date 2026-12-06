---
id: tk-a5b7fe
type: improvement
status: open
priority: high
title: Add multi-size scaling sweeps to cross-language benchmarks
created_at: 2026-12-06T18:17:01Z
updated_at: 2026-12-06T23:06:38Z
created_by: agent
tags: benchmark, scaling, cross-language
depends_on:
---

Extend bench/cross-language/run.py to support a --sweep mode running at least four verified input sizes per workload (for example: Sieve 5k/50k/500k/5M, Queens N=8/10/12, Mandelbrot 130/500/1000/2000).

Acceptance criteria:
- Verify expected oracle checksums independently for every input size across every language.
- Fit and report scaling slope (time per unit work) to separate fixed cell-entry/guard overhead from asymptotic loop throughput and expose L1/L2/L3 cache transitions.
- Prevent single-size over-fitting and publish the sweep schema in bench/cross-language/README.md.

## Container verification
Run `bench/docker/run.sh test` (zero skips) and the affected workload via `bench/docker/run.sh --cpu N -- COMMAND ...`. Build and run agentlang and all comparison languages in that same container. Add missing SDKs and dependencies to `bench/docker/Dockerfile` in this ticket, not to the host.

## Log
- 2026-12-06T18:17:01Z [agent] created
- 2026-12-06T23:06:38Z [codex] updated
