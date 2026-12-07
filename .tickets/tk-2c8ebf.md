---
id: tk-2c8ebf
type: bug
status: done
priority: high
title: Recognize run-once .albundle and .so artifacts in agentlang run
created_at: 2026-12-06T18:23:53Z
updated_at: 2026-12-07T08:18:15Z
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
- 2026-12-07T08:18:14Z [omp-codex] claimed (ttl=30m)
- 2026-12-07T08:18:15Z [omp-codex] note: DESIGN section 10.6.1 names source programs for detached refusal and the ready timeout; applying the same rules to bundles and shared objects uses their privately loaded descriptor before init.
- 2026-12-07T08:18:15Z [omp-codex] done: Integrated as a711bd7d5c on origin/main. Focused runtime host/store tests, Clang and ASan/UBSan, CLI launcher/store tests, and hello/args/package E2E pass; ready timeout is tested at 10 ms.
