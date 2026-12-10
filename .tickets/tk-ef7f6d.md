---
id: tk-ef7f6d
type: improvement
status: done
priority: high
title: Meet the sandbox repeated-pick response latency budget
created_at: 2026-12-08T05:36:47Z
updated_at: 2026-12-08T06:40:16Z
created_by: swarm/omp
tags: sandbox-showcase, live-edit-loop
depends_on: tk-dc4d07, tk-4ee6cd
---

## Problem
Ticket tk-64093b exposes sandbox picks through zorn call. On the existing debug toolchain, 20 sequential samples per size measured end-to-end CLI p95 3145.308 ms at 320x180 and 3915.235 ms at 1280x720, versus the 50 ms ticket budget. commands/call.rs fetches and checks the live IR and commands/unit.rs rebuilds and recompiles a native unit on every invocation.

## Scope
Provide a real repeated-pick request path fast enough for a trusted sandbox frontend, reusing verified work as allowed by DESIGN.md §5.6 and §8.6. A cached unit or other solution must be keyed to the exact live IR, subject, arguments or parameterization, verifier/codegen/toolchain identity and platform as applicable. Preserve all existing trust-boundary and unit-loading checks; no unchecked or stale executable reuse.

## Owned Files
- compiler/crates/zorn-cli/src/commands/call.rs and unit.rs
- compiler/crates/zorn-codegen-c/src/unit.rs as necessary
- compiler/crates/zorn-cli/tests/ (targeted repeated-call tests)
- tests/e2e/linux-language/sandbox-pick.sh and examples/sandbox/pick/ (picker timing harness, coordinated with tk-64093b)

## Acceptance Criteria
- Twenty or more warm repeated picks on a real 320x180 and 1280x720 sandbox each have p95 under 50 ms, measured from client request through validated JSON response. Report the profile, machine, sample distribution and timing boundaries.
- First use, argument changes, live IR/generation changes, process restart, different hosts, corrupted cache and concurrent clients never reuse invalid work; report or rebuild safely.
- Existing pure call argument validation, base/state checks, capability enforcement, structured errors and host isolation are unchanged.

## Verification
- sh tests/e2e/linux-language/sandbox-pick.sh
- cargo test --manifest-path compiler/Cargo.toml -p zorn-cli --test cli

## Log
- 2026-12-08T05:36:47Z [swarm/omp] created
- 2026-12-08T05:38:01Z [swarm/omp] note: The measurements used the same coordinate repeatedly, so they already expose the best-case problem. The under-50-ms acceptance must also use varying in-bounds coordinates covering multiple visible IDs without rebuilding a unit per coordinate, and must verify actual results, not just cached responses.
- 2026-12-08T05:38:07Z [swarm/omp] claimed (ttl=30m)
- 2026-12-08T05:39:07Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:40:07Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:41:07Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:42:07Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:43:07Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:44:07Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:45:07Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:46:03Z [swarm/omp] note: Design question: §8.6 fixes run_eval(ctx, state, result_out) and the existing eval RPC has no input-argument channel. commands/call.rs embeds every JSON argument as a literal in the verified unit; therefore a unit cannot be reused for a different coordinate without another verified executable. How should dynamic arguments cross the host boundary? I am choosing the existing §8.6 interpretation: do not read arguments through ambient I/O, mutate a loaded object, substitute unchecked machine code, or serve cached pick results. A safe parameterized path needs an explicitly admitted descriptor/RPC contract, runtime argument validation and tests, none of which are in this ticket’s Owned Files. The alternative raw-frame observation work in tk-6a7f38 requires a trusted association between each sandbox submission, its ID plane and the confirmed presentation; that association is not present in the autonomous sandbox. I am recording the parameterized pure-unit mechanism as a prerequisite rather than weakening
- 2026-12-08T05:46:03Z [swarm/omp] updated
- 2026-12-08T05:46:04Z [swarm/omp] note: Prerequisite tk-4ee6cd covers the missing checked parameter channel; once it lands, this ticket can implement and measure safe warm unit reuse on the sandbox.
- 2026-12-08T05:46:04Z [swarm/omp] release: Blocked on the checked parameterized pure-unit ABI/RPC prerequisite; no unsafe or coordinate-specific cache was added.
- 2026-12-08T05:50:14Z [swarm/omp] note: Cache implementation note: zorn_ir::TOOLCHAIN is only the verifier identity: zorn-ir/build.rs hashes zorn-syntax, zorn-ir and zorn-check, not zorn-codegen-c or zorn-cli. It is insufficient by itself to key a reusable executable after a generator or wrapper change. The embedded RT_HEADER, exact generated C and codegen identity, compiler/assembler/linker and flags/environment, target and applicable host profile all need identity or a safe cold fallback (§6/A90). native_cache.rs already fingerprints a restricted system compiler and publishes bounded owner-private checksum-validated entries, but it stores object fragments, not a fully linked qualified unit; do not treat a fragment hit as final-object qualification. Current unit::submit sends base_ir_hash but not live.generation; a warmed path must supply base_generation and let the host recheck it at execution, including same-IR repairs.
- 2026-12-08T05:51:36Z [swarm/omp] note: Integration direction from the tk-4ee6cd worker: its proposed eval_prepare/eval_run/eval_release retains a qualified image under a host-incarnation-scoped unit_id, rechecking base, generation, state and imports on every run. A long-lived trusted frontend can prepare once, validate each request and pass changing frame/x/y, then release the unit; it need not build a persistent executable cache or fingerprint an entire C toolchain on every pick. Its setup must still use the compiler’s checked entry/signature path, reject or rebuild on a stale base or restart, and never cache results. The native API is still being implemented, so this is not yet a measured or completed path. The sandbox picker and harness are now integrated on main as 814d78f3761f2a1f5207b7a8c76e910ff347af9f.
- 2026-12-08T05:52:27Z [swarm/omp] note: Timing/verification plan: on each real framebuffer size, warm one checked host-resident unit, choose at least 20 changing in-bounds coordinates covering multiple visible IDs from the independently read depth-tested image.ids plane, and compare every returned PickResult.object.entity with that ID mapping. Measure monotonic client-send through receipt and validation of the JSON result; print the full distribution and nearest-rank p95, and fail at 50 ms. Also change live state under the same IR and repeat a coordinate to prove execution reads current state, exercise stale frame/base and a same-IR generation change, and test two concurrent clients plus invalid/released unit IDs. Never time a cached PickResult or claim the provider-view fixture as sandbox call performance.
- 2026-12-08T06:20:29Z [swarm/omp] claimed (ttl=30m)
- 2026-12-08T06:21:22Z [swarm/omp] heartbeat (ttl=45m)
- 2026-12-08T06:21:22Z [swarm/omp] note: Implementing the requested ticket under the existing swarm/omp reservation, in a dedicated worktree based on origin/main.
- 2026-12-08T06:21:29Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:22:29Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:23:29Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:24:29Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:25:29Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:26:29Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:27:29Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:28:29Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:29:29Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:30:29Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:31:09Z [swarm/omp] note: Acceptance on Intel Core Ultra 7 255H, Linux 7.3.6-11 x86_64/glibc 2.44, checkout debug Rust frontend/CLI, cc -O2 native unit and host, private Xvfb, sandbox paused after a real accepted frame: one checked host-resident unit, 3 warmups, then 40 different in-bounds coordinates per size. Timer: monotonic immediately before writing frontend request through decoding and validating JSON status, frame, dimensions, and entity against the independently read depth-tested ID plane; nearest-rank p95. 320x180: IDs 0–9; samples ms [3.157, 3.222, 3.042, 3.236, 2.949, 2.953, 3.064, 3.011, 2.980, 3.135, 3.166, 2.889, 3.000, 4.145, 2.995, 2.902, 5.304, 2.894, 2.797, 2.764, 2.597, 4.894, 2.869, 3.082, 3.453, 2.951, 2.668, 3.168, 2.925, 2.976, 5.161, 3.163, 3.070, 3.033, 2.971, 5.238, 3.196, 2.964, 2.874, 2.987], p95 5.161 ms. 1280x720: IDs 0,1,2,5,6,9; samples ms [0.910, 0.917, 0.939, 0.918, 1.501, 1.322, 0.933, 0.962, 0.989, 0.866, 0.839, 0.868, 0.865, 0.870, 0.863, 0.855, 0.831, 0.828, 0.850, 0.847, 0.853, 0.861, 0.
- 2026-12-08T06:31:29Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:32:29Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:33:29Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:34:29Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:35:29Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:36:29Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:37:29Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:38:29Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:39:22Z [swarm/omp] note: Final integrated-base acceptance on f5fe69c, with the same machine/profile/timing boundaries as the preceding note: 40 validated picks per size. 320x180 samples ms [0.790,0.855,0.847,0.853,0.810,0.890,0.847,0.834,0.806,0.834,0.763,0.771,0.807,0.774,0.750,0.787,0.771,0.642,0.659,0.658,0.639,0.650,0.655,0.655,0.649,0.675,0.651,0.646,0.643,0.653,0.636,0.632,0.639,0.634,0.648,0.657,0.994,1.026,0.885,0.821], p95 0.890 ms. 1280x720 samples ms [0.789,0.950,0.856,0.841,0.779,0.843,0.800,0.792,0.781,0.800,0.850,0.762,0.816,0.788,0.767,0.746,0.775,0.802,0.770,0.742,0.781,0.787,0.817,0.766,0.756,0.729,0.795,1.070,0.939,0.841,0.777,0.798,0.792,0.836,0.810,0.842,0.811,0.792,0.813,0.824], p95 0.939 ms. The latter run used the same compiler/host binaries as the immediately preceding verified base: intervening updates changed sandbox source, not the toolchain. This is a paused, queue-accepted frame, not continuous-render or confirmed-presentation timing.
- 2026-12-08T06:39:22Z [swarm/omp] done: Implemented and integrated on both origin/main remotes in 8ab5e1a1e77127250e34917a880f5885bbd549d6. Checks: frontend cargo test (2 passed), sh tests/e2e/linux-language/sandbox-pick.sh, cargo test --manifest-path compiler/Cargo.toml -p zorn-cli --test cli (67 passed), and cargo test --manifest-path compiler/Cargo.toml -p zorn-cli --test reuse_cli corrupt_live_base_is_not_used_for_prepared_call (1 passed).
- 2026-12-08T06:40:16Z [swarm/omp] note: Verified implementation published to both release remotes as 8ab5e1a1e77127250e34917a880f5885bbd549d6.
