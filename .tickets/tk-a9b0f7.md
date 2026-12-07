---
id: tk-a9b0f7
type: task
status: done
priority: high
title: Port AWFY NBody benchmark (5-planet symplectic integrator) across languages
created_at: 2026-12-06T18:17:01Z
updated_at: 2026-12-07T00:18:35Z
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
- 2026-12-06T19:44:59Z [agent] updated
- 2026-12-06T19:55:58Z [agent] updated
- 2026-12-06T23:06:38Z [codex] updated
- 2026-12-06T23:59:24Z [herdr-tk-a9b0f7] claimed (ttl=1h)
- 2026-12-07T00:01:55Z [herdr-tk-a9b0f7] note: NBody uses the existing runtime-sized benchmark host. The shared bench/harness/bench_host.c change adds opt-in f64 oracle checks around batches with validation outside the timer. The pinned AWFY reference publishes 1- and 250,000-step energies; the pinned Python kernel supplies the extra 1,000- and 25,000-step oracles. All comparisons use the ticket tolerance of 1e-12.
- 2026-12-07T00:13:08Z [herdr-tk-a9b0f7] note: Implementation 1bfb84d5cfb2128c7b1bbd0e49fc69d0de88a9f7 is on agent/herdr-tk-a9b0f7-UINCpV on both push remotes; author and committer verified. bench/docker/run.sh test passed 25 tests with zero skips on the fetched b9e86ad base plus the ticket changes. The first pinned run matched all three energies in all 11 variants. The full pinned run on the committed tree is in progress before main integration.
- 2026-12-07T00:18:35Z [herdr-tk-a9b0f7] done: Integrated 1bfb84d5cfb2128c7b1bbd0e49fc69d0de88a9f7 into main on Codeberg and GitHub. Verified both Git identities. bench/docker/run.sh test passed 25 tests with zero skips. bench/docker/run.sh --cpu 5 -- python3 -IB bench/cross-language/nbody_bench.py /opt/awfy --cpu 5 passed for 11 variants at 1,000, 25,000, and 250,000 steps (198 timed batches); all reported energies exactly matched the oracles.
