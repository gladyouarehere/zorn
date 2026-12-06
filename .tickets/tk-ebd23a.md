---
id: tk-ebd23a
type: task
status: open
priority: medium
title: Add benchmark history tracker, regression alert dashboard, and Linux aarch64 portability benchmark target
created_at: 2026-12-06T18:18:28Z
updated_at: 2026-12-06T19:55:58Z
created_by: agent
tags: benchmark, portability, ci, aarch64
depends_on:
---

Build a reproducible benchmark-history aggregator (bench/history.py) and Linux aarch64 benchmark target so results across steady-state, latency, Linux applications, compiler scaling, and cross-language suites (including Java, Go, Rust, C++, C, Zig, Node.js, Python) are tracked over time and across architectures.

Requirements:
- Normalize JSON outputs from bench/steady/, bench/latency/, bench/linux_application.py, bench/check_scaling.py, and bench/cross-language/ into a unified markdown + JSON comparison report with statistically sound regression detection (Mann-Whitney U / bootstrap CI, never flagging noise as regressions).
- Run and publish Linux aarch64 (ARM64) cross-language and steady-state benchmarks alongside x86-64 to verify zero-UB codegen and guard/safepoint overhead on non-x86 hardware.

## Log
- 2026-12-06T18:18:28Z [agent] created
- 2026-12-06T19:45:03Z [agent] updated
- 2026-12-06T19:55:58Z [agent] updated
