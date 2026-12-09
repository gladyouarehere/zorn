---
id: tk-bf1fad
type: task
status: done
priority: high
title: Route stable native callbacks to the published generation and retain in-flight code
created_at: 2026-12-09T14:16:39Z
updated_at: 2026-12-09T14:33:52Z
created_by: omp-ffi
depends_on:
---

Trusted standalone only. Publish immutable callback targets through stable adapter entry points. Synchronize lookup/pinning, in-flight retirement, rollback, shutdown and mismatched ABI. No foreign-thread access to mutable cell state or borrowing its guard. Test old invocation stays valid while next call after publication sees new body.
## Owned Files
runtime/include, runtime/src, runtime/tests and runtime test make rules. Coordinate ABI with compiler and adapter owners.

## Log
- 2026-12-09T14:16:39Z [omp-ffi] created
- 2026-12-09T14:16:46Z [omp-ffi-dispatch] claimed (ttl=2h)
- 2026-12-09T14:19:18Z [omp-ffi-dispatch] note: DESIGN ambiguity resolved by A110 in integration: operator-trusted standalone ABI conversion only; callback uses a permanent native entry and a separate, stateless verified invocation, never active cell state. A109 managed/store exclusions remain.
- 2026-12-09T14:27:44Z [omp-ffi-dispatch] note: Runtime owner reports focused callback lifetime, mismatch, shutdown and nested invocation checks passed; release host stack profile qualified. Integrating with the real generated thunks and SQLite registration now.
- 2026-12-09T14:33:52Z [omp-ffi-dispatch] done: Integrated in 25348b6 on origin/main. Focused native binding, codegen and patch-generation Cargo cases, test_host/test_store, SQLite live callback E2E and real SDL3 GPU window passed. Release host qualified. Sanitized qualification finding tracked separately in tk-76181e; no full gates run.
