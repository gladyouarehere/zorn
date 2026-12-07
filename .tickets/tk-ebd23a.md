---
id: tk-ebd23a
type: task
status: done
priority: medium
title: Add benchmark history tracker, regression alert dashboard, and Linux aarch64 portability benchmark target
created_at: 2026-12-06T18:18:28Z
updated_at: 2026-12-07T16:21:20Z
created_by: agent
tags: benchmark, portability, ci, aarch64
depends_on:
---

Build a reproducible benchmark-history aggregator (bench/history.py) and Linux aarch64 benchmark target so results across steady-state, latency, Linux applications, compiler scaling, and cross-language suites (including Java, Go, Rust, C++, C, Zig, Node.js, Python) are tracked over time and across architectures.

Requirements:
- Normalize JSON outputs from bench/steady/, bench/latency/, bench/linux_application.py, bench/check_scaling.py, and bench/cross-language/ into a unified markdown + JSON comparison report with statistically sound regression detection (Mann-Whitney U / bootstrap CI, never flagging noise as regressions).
- Run and publish Linux aarch64 (ARM64) cross-language and steady-state benchmarks alongside x86-64 to verify zero-UB codegen and guard/safepoint overhead on non-x86 hardware.

## Container verification
Run `bench/docker/run.sh test` (zero skips) and the affected workload via `bench/docker/run.sh --cpu N -- COMMAND ...`. Build and run agentlang and all comparison languages in that same container. Add missing SDKs and dependencies to `bench/docker/Dockerfile` in this ticket, not to the host.

## Log
- 2026-12-06T18:18:28Z [agent] created
- 2026-12-06T19:45:00Z [agent] updated
- 2026-12-06T19:55:59Z [agent] updated
- 2026-12-06T23:06:39Z [codex] updated
- 2026-12-07T14:34:39Z [swarm/codex] claimed (ttl=30m)
- 2026-12-07T14:35:14Z [swarm/codex] heartbeat (ttl=45m)
- 2026-12-07T14:35:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T14:36:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T14:37:26Z [swarm/codex] note: DESIGN.md §§6, 7.4 and 10.6 require final-object/host stack qualification for production and qualify x86-64 Linux. The compiler deliberately rejects aarch64 production builds. I will use compiler-verified C for fixed benchmark fixtures in the existing isolated bench_host harness on both architectures, with oracle and sanitizer runs, without changing production admission or advertising a release port.
- 2026-12-07T14:37:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T14:38:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T14:39:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T14:40:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T14:41:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T14:42:21Z [swarm/codex] heartbeat (ttl=45m)
- 2026-12-07T14:42:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T14:43:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T14:44:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T14:45:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T14:46:03Z [swarm/codex] note: History normalizer and native C-fixture workflow are pushed in 33de4e1. History tests pass locally and in both matrix jobs. GitHub Actions run 47845607413 is measuring x86-64 and ARM64. The full container adapter suite and pinned local portability run are still running.
- 2026-12-07T14:46:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T14:47:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T14:48:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T14:49:17Z [swarm/codex] note: Native ARM64 Actions run 47845607413 compiled the verified-fixture emitter, then found SYS_poll absent in three shared sources linked by bench_host. The minimal shared fix uses raw SYS_ppoll with the same timeout and no signal mask on Linux architectures without SYS_poll and retains the existing syscall on x86-64. This is required to build the portability harness; production admission is unchanged.
- 2026-12-07T14:49:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T14:50:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T14:51:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T14:52:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T14:53:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T14:54:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T14:55:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T14:56:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T14:57:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T14:58:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T14:59:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T15:00:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T15:01:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T15:02:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T15:03:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T15:04:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T15:05:06Z [swarm/codex] heartbeat (ttl=45m)
- 2026-12-07T15:05:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T15:06:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T15:07:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T15:08:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T15:09:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T15:10:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T15:11:33Z [swarm/codex] note: Integrated implementation in 975ee82. Runtime test/ASan/compiler checks passed; pinned x86-64 500-LOC scaling produced a verified report with 64 normalized measurements. Native x86-64/ARM64 GitHub Actions run 47850734814 is collecting the first default-branch history archive. The full container adapter suite is still running.
- 2026-12-07T15:11:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T15:12:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T15:13:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T15:14:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T15:15:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T15:16:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T15:17:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T15:18:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T15:19:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T15:20:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T15:21:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T15:22:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T15:23:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T15:24:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T15:25:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T15:25:54Z [swarm/codex] note: Completed bench/docker/run.sh test: 157 passed, zero skips. Local pinned portable run completed UBSan, steady state and all four AWFY workloads with all required languages. The combined local history report also imports the 500-LOC scaling run. Waiting for the native matrix publication before closure.
- 2026-12-07T15:26:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T15:27:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T15:28:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T15:29:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T15:30:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T15:31:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T15:32:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T15:33:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T15:34:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T15:35:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T15:36:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T15:37:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T15:38:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T15:39:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T15:40:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T15:41:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T15:42:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T15:43:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T15:44:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T15:45:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T15:46:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T15:47:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T15:48:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T15:49:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T15:50:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T15:51:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T15:52:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T15:53:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T15:54:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T15:55:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T15:56:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T15:57:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T15:58:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T15:59:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T16:00:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T16:01:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T16:02:05Z [swarm/codex] note: Published and downloaded the first successful native matrix dashboard in GitHub Actions run 47848300958. Verified 32 captures across x86-64 and aarch64, 360 comparable series, all four AWFY workloads with the required languages, and a passing UBSan report on each architecture. Default-branch verification run 47850734814 is still timing.
- 2026-12-07T16:02:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T16:03:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T16:04:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T16:05:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T16:06:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T16:07:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T16:08:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T16:09:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T16:10:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T16:11:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T16:12:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T16:13:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T16:14:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T16:15:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T16:16:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T16:17:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T16:18:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T16:19:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T16:20:40Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T16:21:20Z [swarm/codex] done: Implemented in 975ee82. Passed all 157 container adapter tests with zero skips, pinned AWFY, steady-state and 500-LOC scaling workloads, history tests, and runtime GCC, Clang and ASan/UBSan checks. The main-branch benchmark dashboard published 360 series from 32 native x86-64 and ARM64 captures with both UBSan reports passing. GitHub Actions run 47850734814.
