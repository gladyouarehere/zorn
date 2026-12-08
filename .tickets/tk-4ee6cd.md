---
id: tk-4ee6cd
type: task
status: done
priority: high
title: Add checked parameter inputs for reusable pure call units
created_at: 2026-12-08T05:46:03Z
updated_at: 2026-12-08T06:20:27Z
created_by: swarm/omp
tags: sandbox-showcase, live-edit-loop
depends_on: tk-dc4d07
---

## Problem
`zorn call` embeds every argument in a freshly verified native eval unit. The ABI 1 unit descriptor in DESIGN.md §8.6 and runtime/include/zorn_rt.h passes only context, live state and result storage, so one verified unit cannot safely receive changing frame and coordinate values. A trusted sandbox frontend needs that channel before tk-ef7f6d can meet its varying-coordinate latency criterion without unchecked code or cached answers.

## Scope
Define and implement an explicitly admitted, backwards-compatible parameterized pure-eval-unit mechanism. Amend DESIGN.md §8.6 and §11 with its wire, descriptor, argument and failure semantics and the §2.3 admission. The minimum required input types are `u64` and `i64`, sufficient for `sandbox.pick(in state, frame, x, y)`; all other existing calls must retain their current path. A single checked, stack-qualified unit must be able to run repeatedly with different validated values, without rebuilding the native unit.

Preserve the existing eval/exec ABI and behavior for old units; keep the host's cell, base IR, active generation, state hash, capability/import, descriptor, private-load and guarded-execution checks. Arguments must be decoded with exact signed/unsigned ranges, validated before unit execution, passed without ambient authority or mutable executable code, and inaccessible to other hosts or concurrent requests. Preserve structured errors, source/trap-site accuracy for actual arguments, and the same result and trap semantics as the ordinary pure call. No result caching or unchecked native code.

## Owned Files
- DESIGN.md (§8.6 and a §11 amendment)
- runtime/include/zorn_rt.h, runtime/src/unit.c and the minimum host/JSON code needed for the new channel
- runtime/tests/test_unit.c and runtime/tests/fixtures/ (focused compatibility and malformed-input tests)
- compiler/crates/zorn-check/ and compiler/crates/zorn-codegen-c/src/unit.rs (checked parameterized unit construction and qualification)
- compiler/crates/zorn-cli/src/commands/call.rs, compiler/crates/zorn-cli/src/commands/unit.rs and compiler/crates/zorn-cli/tests/ (pure-call integration)

## Acceptance Criteria
- One verified and qualified unit runs for at least 20 changing in-range `(u64, i64, i64)` argument triples and matches ordinary calls, including observable state-dependent results; no unit rebuild per coordinate.
- Invalid count, JSON types, out-of-range values and duplicate fields fail before dispatch. Boundary values, traps and timeouts preserve existing structured diagnostics and argument source. Existing non-parameterized eval, exec and all other calls remain compatible.
- Base, generation, state type, grants and imports are rechecked on every execution. A generation change, restart, different host, concurrent clients and malformed input cannot run a stale or wrongly parameterized unit.
- Tests demonstrate the same native code is reused while each request uses its own arguments. No cache-hit result may substitute for execution.

## Verification
- `cargo test --manifest-path compiler/Cargo.toml -p zorn-cli --test cli`
- `make -C runtime test asan check-compilers`

## Log
- 2026-12-08T05:46:03Z [swarm/omp] created
- 2026-12-08T05:46:32Z [swarm/omp] claimed (ttl=30m)
- 2026-12-08T05:47:32Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:47:53Z [swarm/omp] heartbeat (ttl=45m)
- 2026-12-08T05:48:32Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:49:32Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:50:32Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:51:04Z [swarm/omp] note: Design question: §8.6 fixes the ABI-1 unit descriptor and unloads each submitted unit; neither permits checked changing inputs or binds reused work to a host incarnation. I am admitting an additive parameterized pure-eval descriptor without altering the existing layout, plus host-scoped prepare/run/release with an unguessable ephemeral handle. Each run validates exact scalar arguments and rechecks the current generation, base, state, imports and grants; the host retains the privately loaded qualified image, never cached results or mutable code. Legacy eval/exec and other calls remain unchanged. The §2.3 admission and wire/failure semantics will be specified in §8.6 and §11.
- 2026-12-08T05:51:32Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:52:01Z [swarm/omp] note: The reusable frontend needs supported live/signature validation and build/prepare/run/release without duplicating binary-private call code. In addition to the owned CLI files, I will add a small zorn_cli public module and make the minimal lib.rs and live-fetch caller changes needed for clean shared reuse.
- 2026-12-08T05:52:32Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:53:32Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:54:32Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:55:32Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:56:32Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:57:32Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:58:32Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:59:32Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:00:32Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:01:32Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:02:32Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:03:32Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:04:32Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:05:32Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:06:32Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:07:32Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:08:32Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:09:32Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:10:32Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:11:32Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:12:32Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:13:32Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:14:32Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:15:32Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:16:32Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:17:01Z [swarm/omp] heartbeat (ttl=45m)
- 2026-12-08T06:17:32Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:18:32Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:19:32Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:20:27Z [swarm/omp] done: Implemented and integrated in 7a02521ba0d2f7ba93c914ac031ff06e99b0340a. Passed cargo test -p zorn-cli --test cli, focused checker/codegen tests, live 24-triple acceptance, and make -C runtime test asan check-compilers. The foreign-UID RPC test was skipped because a second UID requires root.
