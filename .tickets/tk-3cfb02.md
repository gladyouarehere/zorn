---
id: tk-3cfb02
type: task
status: done
priority: medium
title: Add numerical PDE stencil and Barnes-Hut quadtree physics benchmark across languages
created_at: 2026-12-06T18:19:41Z
updated_at: 2026-12-08T04:12:19Z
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
- 2026-12-08T03:52:15Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:53:15Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:54:15Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:55:15Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:56:15Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:57:15Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:58:15Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:59:15Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T04:00:15Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T04:01:15Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T04:02:15Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T04:03:15Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T04:04:15Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T04:05:15Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T04:06:15Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T04:07:15Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T04:08:15Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T04:09:15Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T04:09:48Z [swarm/codex] note: Following the owner’s targeted-check rule in main, stopped the optional full-suite runs before completion. make build-compiler passed on the merged tree; all five PhysicsOracleTests passed without skips. The full-size container workload passed before the merge; a small all-port container run is underway on the merged tree.
- 2026-12-08T04:10:15Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T04:11:15Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T04:12:15Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T04:12:19Z [swarm/codex] done: Integrated as 4d47fd006526e10fbb07b14141e775c0ca77ef29 (implementation 8c5510bb3dc610875b44747905d44587d06f8f43). Checks: make build-compiler; bench/docker/run.sh --cpu 14 -- python3 -IB bench/cross-language/physics/bench.py --cpu 14 --rounds 1 (512 grid and 10000 bodies); bench/docker/run.sh --cpu 13 -- python3 -IB bench/cross-language/physics/bench.py --cpu 13 --rounds 1 --grid-size 16 --bodies 64; PhysicsOracleTests and GameOracleTests after full test discovery (8 passed). Full-suite runs were stopped under the owner’s targeted-check rule.
