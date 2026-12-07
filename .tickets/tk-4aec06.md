---
id: tk-4aec06
type: bug
status: done
priority: high
title: bench_host.c does not build after the al_platform_resolve signature change (tk-5a6d09)
created_at: 2026-12-05T21:31:37Z
updated_at: 2026-12-06T18:43:31Z
created_by: claude
model: claude-opus-5-5
tags: linux-1.0-followup, bench, build
depends_on:
---

Since 458324b (tk-5a6d09, binary standard streams) `al_platform_resolve` in runtime/include/agentlang_platform.h takes a 5th parameter `bool allow_run_once` (7 arguments). bench/harness/bench_host.c:406 still calls it with 6 arguments, so `make bench BENCH_ARGS=--quick` (part of `make test`) fails: 'too few arguments to function al_platform_resolve; expected 7, have 6' under -Werror.

Reproduce on origin/main: make bench BENCH_ARGS=--quick

Fix: pass the allow_run_once flag that matches the host's own use (false for a steady-state benchmark cell unless a benchmark runs a run-once program), keeping the benchmark's import resolution identical to the host's.

## Owned Files
bench/harness/bench_host.c

## Acceptance
make bench BENCH_ARGS=--quick builds and runs; make test passes its bench step.

## Verification
make bench BENCH_ARGS=--quick

## Log
- 2026-12-05T21:31:37Z [claude] created
- 2026-12-06T01:52:56Z [omp] claimed (ttl=1h)
- 2026-12-06T01:56:13Z [omp] done: Fixed in 2e4ad12 on branch agent/tk-4aec06-bench-host: bench/harness/bench_host.c passes allow_run_once=false. Verified: gcc 16.2.1 and clang 23.1.5 compile bench_host.c under -Werror, and make bench BENCH_ARGS=--quick builds bench_host and runs the steady-state phase. The latency phase still fails on this machine because the production host is unqualified with the installed glibc build; filed as tk-f7efe2.
- 2026-12-06T18:43:31Z [agent] claimed (ttl=15m)
- 2026-12-06T18:43:31Z [agent] done: Already fixed on origin/main; bench_host.c further updated for full ABI 1 Bytes/String/Seq/PayloadEnum support in ad091f9 (GCC/Clang clean, step+clone verified).
