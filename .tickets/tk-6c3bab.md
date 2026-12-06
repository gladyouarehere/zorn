---
id: tk-6c3bab
type: task
status: open
priority: high
title: Add sorting and searching benchmark suite (quicksort, mergesort, heapsort, radix, binary search)
created_at: 2026-12-06T18:18:27Z
updated_at: 2026-12-06T23:06:38Z
created_by: agent
tags: benchmark, algorithms, seq, cross-language
depends_on:
---

Benchmark deterministic sorting and binary-search kernels over Seq<i64> and Seq<String> across 10k, 100k, and 1M elements in bench/cross-language/.

Workloads & anti-cheating checks:
- Cover four input distributions: pseudorandom (fixed seed), nearly sorted, reverse sorted, and high-duplicate cardinality.
- Compare identical pure-language implementations (no hidden call to libc qsort unless reported separately as a stdlib comparison) across agentlang, C, C++, Rust, Java, Go, Zig, Node.js, and Python.
- Verify sortedness plus permutation hash (XOR/FNV multiset checksum) after every timed run so dropped or corrupted elements fail loudly.

## Container verification
Run `bench/docker/run.sh test` (zero skips) and the affected workload via `bench/docker/run.sh --cpu N -- COMMAND ...`. Build and run agentlang and all comparison languages in that same container. Add missing SDKs and dependencies to `bench/docker/Dockerfile` in this ticket, not to the host.

## Log
- 2026-12-06T18:18:27Z [agent] created
- 2026-12-06T19:45:03Z [agent] updated
- 2026-12-06T19:55:58Z [agent] updated
- 2026-12-06T23:06:38Z [codex] updated
