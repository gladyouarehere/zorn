---
id: tk-3cfb02
type: task
status: in_progress
priority: medium
title: Add numerical PDE stencil and Barnes-Hut quadtree physics benchmark across languages
created_at: 2026-12-06T18:19:41Z
updated_at: 2026-12-08T03:51:15Z
created_by: agent
claimed_by: swarm/codex
claimed_host: host-8e5fd4159b34
claim_token: d932205a
claimed_at: 2026-12-08T03:06:11Z
lease_until: 2026-12-08T04:21:15Z
workspace_branch: agent/tk-3cfb02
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
- 2026-12-08T03:06:11Z [swarm/codex] claimed (ttl=30m)
- 2026-12-08T03:06:29Z [swarm/codex] heartbeat (ttl=45m)
- 2026-12-08T03:07:11Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:08:11Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:09:11Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:10:11Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:11:11Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:12:11Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:13:11Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:14:11Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:15:11Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:15:45Z [swarm/codex] note: Implemented the initial Jacobi and Barnes-Hut ports and an independent recursive-partition numerical oracle in the dedicated worktree. Small oracle controls pass locally; container compiler and cross-language verification are in progress. Next: compile and correct the ports, then run the full container gates.
- 2026-12-08T03:16:11Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:17:11Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:18:11Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:19:11Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:20:11Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:21:11Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:22:11Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:23:11Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:24:11Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:24:22Z [swarm/codex] note: Verification commands: bench/docker/run.sh test; bench/docker/run.sh --cpu 14 -- python3 -IB bench/cross-language/physics/bench.py --cpu 14 --rounds 10. Select an available CPU on the test host. The small container matrix passes for all ports; full-size runs and the full zero-skip gate are in progress.
- 2026-12-08T03:25:11Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:26:11Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:27:11Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:28:11Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:29:11Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:30:11Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:31:12Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:32:13Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:33:15Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:34:15Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:35:15Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:36:15Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:36:30Z [swarm/codex] note: Full-size container verification passed with one round on CPU 14 for all ten implementations: 512x512 Jacobi (200 steps) max element error 1.10e-14 against the analytic oracle; 10,000-body Barnes-Hut (three steps) matched the independent recursive-partition oracle. Recorded in bench/cross-language/physics-verification-run.json. This is a correctness run; the runner defaults to ten rounds for balanced timing. Full zero-skip suite is still running.
- 2026-12-08T03:37:15Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:38:15Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:39:15Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:40:15Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:41:15Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:42:15Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:43:15Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:44:15Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:45:15Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:46:15Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:47:15Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:48:15Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:49:12Z [swarm/codex] note: Checkpoint: implementation and full-size one-round verification are committed and pushed on agent/tk-3cfb02 at 8c5510bb3dc610875b44747905d44587d06f8f43. The zero-skip container suite is still running; integration into main and ticket closure remain.
- 2026-12-08T03:49:15Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:50:15Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:51:15Z [swarm/codex] heartbeat (ttl=30m)
