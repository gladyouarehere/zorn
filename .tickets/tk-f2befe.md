---
id: tk-f2befe
type: task
status: open
priority: high
title: Add cross-language memory footprint (RSS/PSS) and allocation-rate benchmark suite
created_at: 2026-12-06T18:17:01Z
updated_at: 2026-12-06T19:55:58Z
created_by: agent
tags: benchmark, memory, cross-language
depends_on:
---

Create a dedicated memory benchmark suite under bench/cross-language/ comparing agentlang's zero-GC allocation domains against Java (G1GC/ZGC/SerialGC with default and tuned -Xmx), Go, Rust, C++, Zig, Node.js (V8), and Python.

Workloads & metrics:
- Working sets of 1 MiB, 16 MiB, and 128 MiB across long-lived arenas/tables and short-lived allocation churn.
- Report peak RSS (ru_maxrss), proportional set size (/proc/<pid>/smaps_rollup PSS), agentlang al_domain_bytes overhead ratio, allocation throughput (MiB/s), and p99/p99.9 pause spikes (exposing GC stop-the-world vs deterministic domain release).

## Log
- 2026-12-06T18:17:01Z [agent] created
- 2026-12-06T19:45:03Z [agent] updated
- 2026-12-06T19:55:58Z [agent] updated
