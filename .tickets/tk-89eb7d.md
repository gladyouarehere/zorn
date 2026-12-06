---
id: tk-89eb7d
type: task
status: open
priority: medium
title: Compare binary I/O and text processing across languages on a shared corpus
created_at: 2026-12-06T10:21:53Z
updated_at: 2026-12-06T23:06:39Z
created_by: release-review
tags: benchmark, linux, io, java, cross-language
depends_on:
---

Extend the cross-language benchmarks in bench/cross-language/ beyond small CPU kernels with the same byte-stream word counter and bounded HTTP/1.1 request-header parser across agentlang, C (GCC/Clang), C++, Rust, Go, Java (OpenJDK/HotSpot), JavaScript (Node.js/V8), Zig, LuaJIT, and Python.

Dataset and anti-cheating requirements:
- Generate small (64 KiB), medium (4 MiB), and large (64 MiB) deterministic inputs from a recorded seed, including empty lines, multibyte UTF-8 text (Latin, Greek, Cyrillic, CJK, emoji), invalid UTF-8 rejection cases where applicable, and an over-limit header rejection case.
- Enforce strict semantic equivalence across every language: identical UTF-8 validation rules, identical whitespace/tokenization rules, identical byte-for-byte sorted output (verified against an independent oracle SHA-256 digest), and no skipped validation or shortcut fast paths.
- Publish both cold end-to-end CLI runs (pre-built binary / JVM startup) and warm in-process parser runs separately so JIT runtimes (Java HotSpot, V8, LuaJIT) show their warmup curve alongside steady-state throughput.
- Report wall time (median, p95, min, max), throughput (MiB/s), peak RSS (KiB), raw samples, compiler/runtime flags, buffering strategy, and CPU/power conditions on a pinned CPU.

## Container verification
Run `bench/docker/run.sh test` (zero skips) and the affected workload via `bench/docker/run.sh --cpu N -- COMMAND ...`. Build and run agentlang and all comparison languages in that same container. Add missing SDKs and dependencies to `bench/docker/Dockerfile` in this ticket, not to the host. For disk measurements pass `--io-dir DIR` and use `/io-work`.

## Log
- 2026-12-06T10:21:53Z [release-review] created
- 2026-12-06T18:15:42Z [agent] updated
- 2026-12-06T19:45:03Z [agent] updated
- 2026-12-06T19:55:58Z [agent] updated
- 2026-12-06T23:06:39Z [codex] updated
