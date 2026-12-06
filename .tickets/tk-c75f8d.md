---
id: tk-c75f8d
type: task
status: open
priority: low
title: Add C#/.NET (CoreCLR and NativeAOT) and SBCL/OCaml runners to cross-language benchmarks
created_at: 2026-12-06T18:17:01Z
updated_at: 2026-12-06T19:55:58Z
created_by: agent
tags: benchmark, dotnet, csharp, cross-language
depends_on:
---

Add optional runners in bench/cross-language/ for C#/.NET (CoreCLR tiered JIT and NativeAOT), SBCL (Common Lisp native compiler), and OCaml when installed on the host.

Requirements:
- Reuse upstream AWFY sources where available (e.g., benchmarks/C#/) and matched ports for SBCL/OCaml, verifying identical oracle results on every run.
- Report startup, warmup (for JIT), steady-state median/p95, peak RSS, and binary size cleanly in the shared JSON schema.

## Log
- 2026-12-06T18:17:01Z [agent] created
- 2026-12-06T19:45:03Z [agent] updated
- 2026-12-06T19:55:58Z [agent] updated
