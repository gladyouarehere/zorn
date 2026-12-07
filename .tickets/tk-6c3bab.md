---
id: tk-6c3bab
type: task
status: done
priority: high
title: Add sorting and searching benchmark suite (quicksort, mergesort, heapsort, radix, binary search)
created_at: 2026-12-06T18:18:27Z
updated_at: 2026-12-07T02:35:27Z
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
- 2026-12-06T19:45:00Z [agent] updated
- 2026-12-06T19:55:59Z [agent] updated
- 2026-12-06T23:06:38Z [codex] updated
- 2026-12-07T01:52:51Z [herdr-tk-6c3bab] claimed (ttl=1h)
- 2026-12-07T02:12:34Z [herdr-tk-6c3bab] heartbeat (ttl=2h)
- 2026-12-07T02:18:13Z [herdr-tk-6c3bab] note: Implementation is in the registered branch agent/herdr-tk-6c3bab-UINCpV as uncommitted changes. The baseline shared-container suite passed 56 tests with zero skips, and the nine-language 33-element matrix passed. The full 10k/100k/1M matrix and updated tests are running; still need integration with the latest main, final verification, commit, and push.
- 2026-12-07T02:28:00Z [herdr-tk-6c3bab] note: Committed as dc16d7f and merged current main in 0a026fb; the topic branch is pushed to both configured remotes. Shared-container verification passed 73 tests with zero skips on the previous merged revision; targeted checks passed on all nine languages at 10k, 100k and 1M. The newest combined full suite and the 120-case matrix remain running before main integration.
- 2026-12-07T02:35:27Z [herdr-tk-6c3bab] done: Implemented in dc16d7f and integrated as 0a026fb on both main remotes. bench/docker/run.sh test --cpu 2 passed 76 tests with zero skips. The pinned full sorting matrix passed 120 cases and 1080 samples across nine languages at 10k, 100k and 1M; the merged-revision duplicate radix and binary-search checks also passed at all three sizes.
