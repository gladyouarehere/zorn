---
id: tk-4b68ea
type: task
status: open
priority: high
title: Add hash-map benchmark suite comparing stdlib/textmap against HashMap/unordered_map/dict across languages
created_at: 2026-12-06T18:18:27Z
updated_at: 2026-12-06T23:06:38Z
created_by: agent
tags: benchmark, stdlib, maps, cross-language
depends_on:
---

Benchmark stdlib/textmap/map.al against Rust HashMap, C++ std::unordered_map, Java java.util.HashMap, Go map, Node.js Map, and Python dict at 1k, 10k, 100k, and 500k string keys.

Operations to measure separately:
- Bulk insert (fresh and pre-sized where supported)
- 100% hit lookup, 100% miss lookup, and mixed 50/50 Zipfian lookup
- In-place value update and steady-state insert+delete churn (explicitly exposing deletion scaling)
- Full iteration + deterministic checksum verification and peak RSS (KiB).

## Container verification
Run `bench/docker/run.sh test` (zero skips) and the affected workload via `bench/docker/run.sh --cpu N -- COMMAND ...`. Build and run agentlang and all comparison languages in that same container. Add missing SDKs and dependencies to `bench/docker/Dockerfile` in this ticket, not to the host.

## Log
- 2026-12-06T18:18:27Z [agent] created
- 2026-12-06T19:45:03Z [agent] updated
- 2026-12-06T19:55:58Z [agent] updated
- 2026-12-06T23:06:38Z [codex] updated
