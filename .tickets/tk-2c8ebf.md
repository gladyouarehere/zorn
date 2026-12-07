---
id: tk-2c8ebf
type: bug
status: done
priority: high
title: Recognize run-once .albundle and .so artifacts in agentlang run
created_at: 2026-12-06T18:23:53Z
updated_at: 2026-12-07T08:13:29Z
created_by: agent
tags: cli, run-once
depends_on:
---

In compiler/crates/al-cli/src/commands/run.rs (lines 92-95, 125), run_once detection inspects only source/project inputs and .alpkg package.json, ignoring plain .albundle directories (produced by `agentlang build`) and .so binaries.

Concrete failures:
1. `agentlang run foo.albundle --detach` bypasses refuse_run_once_flags, executes main inside al_host_create, exits immediately, and reports exit 0 detached startup instead of E_USAGE.
2. Foreground `agentlang run foo.albundle` enforces ready_timeout = 60 s even though a run-once host finishes main before emitting its ready line, killing any run-once bundle taking > 60 s with E_HOST_START.

Acceptance criteria:
- Record run_once in bundle manifest.json (or inspect the cell descriptor / host ready contract) so agentlang run enforces refuse_run_once_flags and disables READY_TIMEOUT for run-once .albundle artifacts consistently with source and package runs.
- Add regression tests in compiler/crates/al-cli/tests/ covering `--detach` rejection and long-running run-once bundles.

## Log
- 2026-12-06T18:23:53Z [agent] created
- 2026-12-07T04:42:18Z [swarm/codex] claimed (ttl=30m)
- 2026-12-07T04:43:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T04:44:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T04:45:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T04:46:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T04:47:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T04:48:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T04:49:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T04:50:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T04:51:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T04:52:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T04:53:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T04:54:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T04:55:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T04:56:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T04:57:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T04:58:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T04:59:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T05:00:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T05:01:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T05:02:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T05:03:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T05:04:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T05:04:43Z [agent] release: Swarm stopped before completion. Inspect the worker log and registered branch.
- 2026-12-07T07:56:42Z [omp-codex] claimed (ttl=45m)
- 2026-12-07T08:01:42Z [omp-codex] note: DESIGN §10.6.1 names source programs for --detach and ready timeout; this ticket extends the same behavior to built bundles and shared objects. I will use the actual privately loaded descriptor before init, not infer the mode from mutable manifest metadata. This preserves the existing lifecycle, capability and loading rules.
- 2026-12-07T08:07:43Z [omp-codex] note: Descriptor-based pre-init notification and detached refusal implemented. Focused checks pass: runtime test_host and test_store, CLI launcher tests (6), store tests (11), and a 10 ms ready-timeout regression. Next: integrate and close.
- 2026-12-07T08:13:29Z [omp-codex] done: Integrated as a711bd7d5c on origin/main. Focused runtime host/store tests, Clang and ASan/UBSan, CLI launcher/store tests, and hello/args/package E2E pass; ready timeout is tested at 10 ms.
