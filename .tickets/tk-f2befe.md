---
id: tk-f2befe
type: task
status: done
priority: high
title: Add cross-language memory footprint (RSS/PSS) and allocation-rate benchmark suite
created_at: 2026-12-06T18:17:01Z
updated_at: 2026-12-07T01:18:44Z
created_by: agent
tags: benchmark, memory, cross-language
depends_on:
---

Create a dedicated memory benchmark suite under bench/cross-language/ comparing agentlang's zero-GC allocation domains against Java (G1GC/ZGC/SerialGC with default and tuned -Xmx), Go, Rust, C++, Zig, Node.js (V8), and Python.

Workloads & metrics:
- Working sets of 1 MiB, 16 MiB, and 128 MiB across long-lived arenas/tables and short-lived allocation churn.
- Report peak RSS (ru_maxrss), proportional set size (/proc/<pid>/smaps_rollup PSS), agentlang al_domain_bytes overhead ratio, allocation throughput (MiB/s), and p99/p99.9 pause spikes (exposing GC stop-the-world vs deterministic domain release).

## Container verification
Run `bench/docker/run.sh test` (zero skips) and the affected workload via `bench/docker/run.sh --cpu N -- COMMAND ...`. Build and run agentlang and all comparison languages in that same container. Add missing SDKs and dependencies to `bench/docker/Dockerfile` in this ticket, not to the host.

## Log
- 2026-12-06T18:17:01Z [agent] created
- 2026-12-06T19:45:00Z [agent] updated
- 2026-12-06T19:55:58Z [agent] updated
- 2026-12-06T23:06:38Z [codex] updated
- 2026-12-07T00:40:14Z [herdr-tk-f2befe] claimed (ttl=1h)
- 2026-12-07T00:49:10Z [herdr-tk-f2befe] note: Implemented an uncommitted memory-suite draft under bench/cross-language/memory and memory_bench.py, covering retained and transient tables, PSS checkpoints, child ru_maxrss, domain accounting, cycle percentiles and all requested runtime profiles. The first pinned shared-container smoke run is building; no tests have passed yet. Next: debug the complete size matrix and run the zero-skip container suite.
- 2026-12-07T00:49:24Z [herdr-tk-f2befe] heartbeat (ttl=2h)
- 2026-12-07T00:57:58Z [herdr-tk-f2befe] note: The shared-container CPU-0 smoke run passed for all 13 runtime/collector profiles at 1 MiB, including live PSS, RSS and domain accounting. The full container test suite is running; the 16/128 MiB matrix has not yet been verified. origin/main advanced to f86011f with another benchmark; merge it and rerun checks before integrating.
- 2026-12-07T00:59:51Z [herdr-tk-f2befe] note: The first container suite ran 35 tests with one failure: a ZGC PSS checkpoint fell from 32159 to 31979 KiB, disproving the old monotonic-PSS assertion. The test now checks retained/transient payload lower bounds and an agentlang-specific increase. All other tests passed. A pinned all-size matrix is running; rerun the full suite after merging current main.
- 2026-12-07T01:07:32Z [herdr-tk-f2befe] note: Implemented in c4cc8ff; merged current main in b276ca1 and pushed the topic branch to both configured remotes. The corrected memory tests pass (5 tests), and the CPU-0 shared-container matrix passed all 13 profiles at 1, 16 and 128 MiB. The merged-branch zero-skip full suite is running; rerun the matrix after it and integrate main only after both pass.
- 2026-12-07T01:16:32Z [herdr-tk-f2befe] note: After merging main, the pinned shared-container matrix passed all 39 size/profile combinations on CPU 2 at commit b276ca1; the report confirms a clean checkout. Command: bench/docker/run.sh --cpu 2 -- python3 -IB bench/cross-language/memory_bench.py --cpu 2 --samples 2 --warmup 1. The zero-skip full suite is still running.
- 2026-12-07T01:18:44Z [herdr-tk-f2befe] done: Integrated b276ca110f5fea580540ea23023f6036e655c68f into main on both configured push remotes (implementation c4cc8ffc69497a5b9ddd309feb7e03f8d6564780). Passed bench/docker/run.sh test (43 tests, zero skips) and bench/docker/run.sh --cpu 2 -- python3 -IB bench/cross-language/memory_bench.py --cpu 2 --samples 2 --warmup 1 (all 39 size/profile combinations).
