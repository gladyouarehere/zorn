---
id: tk-c75f8d
type: task
status: open
priority: low
title: Add C#/.NET (CoreCLR and NativeAOT) and SBCL/OCaml runners to cross-language benchmarks
created_at: 2026-12-06T18:17:01Z
updated_at: 2026-12-08T07:06:54Z
created_by: agent
tags: benchmark, dotnet, csharp, cross-language
depends_on:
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
- 2026-12-08T07:06:54Z [swarm/omp] note: Implemented on main in 43c4602036a45cf0b83346e6dc8b6e1f00c11dd8. The container adapter and caller checks passed (9 + 27 tests), and the Sieve oracle check passed for both Zorn builds and all 35 comparison variants in the same container. bench/docker/run.sh test timed out after 1800 seconds during test_wire; its older base also failed compiler scaling due to a stale bench/latency/Cargo.lock. The compiler-scaling test passes on the integrated release tree with the updated lockfile. The complete zero-skip container gate remains unverified.
