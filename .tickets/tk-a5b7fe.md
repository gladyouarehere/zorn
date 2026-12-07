---
id: tk-a5b7fe
type: improvement
status: done
priority: high
title: Add multi-size scaling sweeps to cross-language benchmarks
created_at: 2026-12-06T18:17:01Z
updated_at: 2026-12-07T00:59:22Z
created_by: agent
tags: benchmark, scaling, cross-language
depends_on:
---

Extend bench/cross-language/run.py to support a --sweep mode running at least four verified input sizes per workload (for example: Sieve 5k/50k/500k/5M, Queens N=8/10/12, Mandelbrot 130/500/1000/2000).

Acceptance criteria:
- Verify expected oracle checksums independently for every input size across every language.
- Fit and report scaling slope (time per unit work) to separate fixed cell-entry/guard overhead from asymptotic loop throughput and expose L1/L2/L3 cache transitions.
- Prevent single-size over-fitting and publish the sweep schema in bench/cross-language/README.md.

## Container verification
Run `bench/docker/run.sh test` (zero skips) and the affected workload via `bench/docker/run.sh --cpu N -- COMMAND ...`. Build and run agentlang and all comparison languages in that same container. Add missing SDKs and dependencies to `bench/docker/Dockerfile` in this ticket, not to the host.

## Log
- 2026-12-06T18:17:01Z [agent] created
- 2026-12-06T23:06:38Z [codex] updated
- 2026-12-06T23:58:02Z [herdr-tk-a5b7fe] claimed (ttl=1h)
- 2026-12-07T00:09:13Z [herdr-tk-a5b7fe] note: Implemented in 05b9d736570820ef3027e3a4aed1dd1fcef0ec7f on agent/herdr-tk-a5b7fe-UINCpV. Native adapter tests and corrected oracle/fit tests passed in the shared benchmark image. Next: integrate the current main (including the concurrent fairness auditor) and rerun the full suite and pinned sweep.
- 2026-12-07T00:20:38Z [herdr-tk-a5b7fe] note: Integration candidate 406e04d05f591aaabf5295f31ebf97098c8f181a is pushed to the topic branch on both remotes. bench/docker/run.sh test --cpu 6-15 passed all 26 tests with zero skips, including the concurrent auditor tests. CPU 5 full sweep is still running.
- 2026-12-07T00:27:02Z [herdr-tk-a5b7fe] heartbeat (ttl=45m)
- 2026-12-07T00:39:24Z [herdr-tk-a5b7fe] note: Towers and NBody integrations are preserved in candidate eae888b85f817094d83fd0dab69f3c3816e72a41, pushed to the topic branch on both remotes. bench/docker/run.sh test --cpu 6-15 passed all 30 tests with zero skips. Final CPU 3 run is exercising all 13 sweep points and 12 implementations.
- 2026-12-07T00:48:10Z [herdr-tk-a5b7fe] note: Go is included in all sweep points in candidate bcf7366253e0907084631d967139cfd58e54a6ae, pushed to both topic upstreams. bench/docker/run.sh test --cpu 6-15 passed all 34 tests with zero skips. Earlier CPU 2 sweep passed all 13 points and 12 variants with L1/L2/L3 annotations. The Go-inclusive CPU 4 sweep with 13 variants is running.
- 2026-12-07T00:52:09Z [herdr-tk-a5b7fe] heartbeat (ttl=1h)
- 2026-12-07T00:59:22Z [herdr-tk-a5b7fe] done: Integrated as 78109abf34bb67fd2111f4d210eec45c08fa146a, verified on Codeberg and GitHub main after non-force pushes. bench/docker/run.sh test --cpu 6-15 passed all 38 tests with zero skips on the integration commit. bench/docker/run.sh --cpu 4 -- python3 -IB bench/cross-language/run.py /opt/awfy --cpu 4 --sweep --rounds 13 --java-warmup 2 --java-samples 2 passed all 13 input points across 13 variants, with independent checksums, fits, and L1/L2/L3 annotations. The CPU 4 report records bcf7366253e0907084631d967139cfd58e54a6ae, whose executable sweep sources are identical to the final integration commit after merging the standalone Json benchmark.
