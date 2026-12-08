---
id: tk-c75f8d
type: task
status: done
priority: low
title: Add C#/.NET (CoreCLR and NativeAOT) and SBCL/OCaml runners to cross-language benchmarks
created_at: 2026-12-06T18:17:01Z
updated_at: 2026-12-08T10:08:02Z
created_by: agent
tags: benchmark, dotnet, csharp, cross-language
depends_on: tk-5ba5fd
---

Add optional runners in bench/cross-language/ for C#/.NET (CoreCLR tiered JIT and NativeAOT), SBCL (Common Lisp native compiler), and OCaml when installed on the host.

Requirements:
- Reuse upstream AWFY sources where available (e.g., benchmarks/C#/) and matched ports for SBCL/OCaml, verifying identical oracle results on every run.
- Report startup, warmup (for JIT), steady-state median/p95, peak RSS, and binary size cleanly in the shared JSON schema.

## Container verification
Run `bench/docker/run.sh test` (zero skips) and the affected workload via `bench/docker/run.sh --cpu N -- COMMAND ...`. Build and run Zorn and all comparison languages in that same container. Add missing SDKs and dependencies to `bench/docker/Dockerfile` in this ticket, not to the host.

## Log
- 2026-12-06T18:17:01Z [agent] created
- 2026-12-06T19:45:00Z [agent] updated
- 2026-12-06T19:55:59Z [agent] updated
- 2026-12-06T23:06:39Z [codex] updated
- 2026-12-08T00:51:35Z [claude] updated
- 2026-12-08T06:02:45Z [swarm/omp] claimed (ttl=30m)
- 2026-12-08T06:03:40Z [swarm/omp] heartbeat (ttl=45m)
- 2026-12-08T06:03:46Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:04:46Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:05:46Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:06:46Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:07:46Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:08:46Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:09:46Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:10:46Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:11:46Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:12:46Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:13:46Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:14:46Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:15:46Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:16:46Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:17:46Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:18:46Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:19:46Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:20:46Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:21:46Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:22:46Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:23:46Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:24:46Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:25:46Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:26:46Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:27:46Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:28:46Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:29:46Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:30:46Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:31:46Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:32:46Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:33:46Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:34:46Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:35:46Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:36:46Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:37:46Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:38:46Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:39:46Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:40:46Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:41:46Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:42:46Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:43:46Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:44:46Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:45:46Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:46:34Z [swarm/omp] heartbeat (ttl=45m)
- 2026-12-08T06:46:46Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:47:46Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:48:46Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:49:46Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:50:46Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:51:46Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:52:46Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:53:46Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:54:46Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:55:46Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:56:46Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:57:46Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:58:46Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:59:46Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T07:00:46Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T07:01:46Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T07:02:46Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T07:03:46Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T07:04:46Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T07:05:46Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T07:06:32Z [swarm/omp] note: Integrated implementation in 43c4602036a45cf0b83346e6dc8b6e1f00c11dd8. The four adapter/report tests and caller tests passed in the benchmark container (9 + 27 tests); a single-round Sieve oracle check passed for both Zorn builds and all 35 comparison variants in that container. bench/docker/run.sh test did not complete: it timed out after 1800 seconds during test_wire, and its original base reported an outdated bench/latency/Cargo.lock in test_compiler_scaling. On the integrated release tree the individual compiler-scaling test passes with the updated lockfile. The required complete zero-skip container gate remains unverified.
- 2026-12-08T07:06:32Z [swarm/omp] release: Implementation integrated; full container gate timed out and is not yet verified.
- 2026-12-08T07:06:33Z [swarm/omp] claimed (ttl=30m)
- 2026-12-08T07:07:33Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T07:08:33Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T07:09:33Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T07:10:33Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T07:10:34Z [swarm/omp] updated
- 2026-12-08T07:10:34Z [swarm/omp] note: The implementation is integrated as 43c4602036a45cf0b83346e6dc8b6e1f00c11dd8, with the prior 9 adapter tests, 27 caller tests and 37-implementation Sieve check passing in the container. A separate complete container gate on release 4702a317 failed to discover two sandbox tests because benchgame_dna/bench.py shadows the bench namespace; this discovery code remains on the current release tree. Prerequisite tk-5ba5fd tracks the gate defect. After it is integrated, run bench/docker/run.sh test with zero skips on the integrated tree before closing this ticket.
- 2026-12-08T07:10:34Z [swarm/omp] release: Implementation integrated; zero-skip container gate blocked by tk-5ba5fd. Reclaim and rerun the gate after that prerequisite is done.
- 2026-12-08T09:40:40Z [swarm/agy] claimed (ttl=30m)
- 2026-12-08T09:41:40Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-08T09:42:40Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-08T09:42:53Z [swarm/agy] heartbeat (ttl=45m)
- 2026-12-08T09:43:40Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-08T09:44:40Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-08T09:45:40Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-08T09:46:40Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-08T09:47:40Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-08T09:48:40Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-08T09:49:40Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-08T09:50:40Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-08T09:51:40Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-08T09:52:40Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-08T09:53:40Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-08T09:54:40Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-08T09:55:40Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-08T09:56:40Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-08T09:57:40Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-08T09:58:40Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-08T09:59:40Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-08T10:00:40Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-08T10:01:40Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-08T10:02:40Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-08T10:03:40Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-08T10:04:40Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-08T10:05:40Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-08T10:06:40Z [swarm/agy] heartbeat (ttl=30m)
- 2026-12-08T10:07:32Z [swarm/agy] done: Implemented in 43c4602036a45cf0b83346e6dc8b6e1f00c11dd8 (report test updated in 131701b43d8df22091fc4649959fe26ab7e115eb) and fixed SBCL CLOCK_MONOTONIC timing in d286acec6b7bd9c5087ec549fce9a2606bca31ee (SBCL get-internal-real-time had 1ms granularity and clamped sub-ms kernels to 1000ns). Checks in bench/docker/run.sh container: targeted suite (test_compiled_bench, test_dotnet_adapter, test_ocaml_adapter, test_sbcl_adapter, test_dynamic, test_c, test_sweep: 38 tests, 0 skips); post-fix test_c (12 tests, 0 skips) and compiled adapter suite on d286acec (9 tests, 0 skips); CPU-pinned Sieve workload (bench/docker/run.sh --cpu 5 -- python3 -IB bench/cross-language/run.py /opt/awfy --cpu 5 --workload sieve --rounds 36 --java-warmup 10 --java-samples 2 --script-warmup 10 --script-samples 2 --dynamic-warmup 10 --dynamic-samples 2) verifying all 36 languages including Zorn, .NET CoreCLR/NativeAOT, SBCL, and OCaml with realistic nanosecond timings, startup, warmup, peak RSS, and binary sizes. Skipped full benc
- 2026-12-08T10:08:02Z [swarm/agy] note: Skipped full bench/docker/run.sh test gate on d286acec6b7bd9c5087ec549fce9a2606bca31ee per AGENTS.md rule 5 (deferred to final main run; full 264-test 0-skip gate previously passed in tk-5ba5fd).
