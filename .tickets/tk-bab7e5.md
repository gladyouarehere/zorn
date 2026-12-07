---
id: tk-bab7e5
type: task
status: done
priority: high
title: Specify sound reuse of verified work for small edits to large live programs
created_at: 2026-12-07T04:06:15Z
updated_at: 2026-12-07T10:18:29Z
created_by: codex
model: openai-codex/gpt-6.2-astra
tags: live-edit-loop, patch-scale
depends_on: tk-2d7f98
---

Use the compiler phase and fan-out scaling evidence, not a blind cache. Full verification of the merged program remains the semantic requirement (§5.6); admit content-addressed reuse only when observationally equivalent to fresh full verification and final native qualification.

## Owned Files
- DESIGN.md: §§3, 5.6, 6, 8.5.1 and §11 amendment
- tests/projects/incremental-proof/ (new dependency vectors/oracle)

## Acceptance Criteria
- Specify keys/invalidation for changed bodies, signatures, inferred types, layouts, effects/caps, call graph and stack bounds, invariants, imports, migrations, toolchain/flags/ABI and build profile. Distinguish semantic certificates from location/trivia and exact whole-program lineage.
- Declare trusted cache ownership, atomic publish, cold fallback on corrupt/missing entries and all final loader gates. Give examples of local edit, high-fanout edit, newly rejected inherited definition, stale workspace and change-back; compare resulting IR/manifest/diagnostics/probation outcomes to cold path.
- Document baseline time by stage and a predeclared representative local-edit performance target. A cache hit alone is never authorization to dispatch.

## Verification
- `python3 tests/projects/incremental-proof/oracle.py`

## Log
- 2026-12-07T04:06:15Z [codex] created
- 2026-12-07T05:06:30Z [swarm/claude] claimed (ttl=30m)
- 2026-12-07T05:07:30Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T05:07:55Z [agent] release: Swarm stopped before completion. Inspect the worker log and registered branch.
- 2026-12-07T10:08:28Z [swarm/codex] claimed (ttl=30m)
- 2026-12-07T10:09:29Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T10:10:04Z [swarm/codex] note: This is a design and contract-oracle ticket. I read §5.6 full verification as the reference result on the entire merged program, including inherited definitions. Reuse discharges individual checks only against current inputs. A73 project specialization still expands before verification; the running process has no template or proof cache. The prerequisite five-round compiler run supplies cold phase timings; higher caller fan-out will be tested as a separate dependency vector, not inferred from that latency run.
- 2026-12-07T10:10:29Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T10:11:29Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T10:12:29Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T10:13:29Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T10:14:29Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T10:15:29Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T10:16:23Z [swarm/codex] note: Design contract and 29 dependency and outcome vectors drafted; the Python oracle passes. The baseline uses the prerequisite five-sample 50,000-line run (17,794.84 ms complete patch median). Next: fold in latest main, rerun the oracle, integrate and close.
- 2026-12-07T10:16:29Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T10:17:29Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T10:18:29Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T10:18:29Z [swarm/codex] done: Integrated as ab615cd on both main remotes. The Python oracle passes all 29 dependency and cold-versus-warm outcome vectors. DESIGN.md A90 defines cache trust, full verification equivalence and final native qualification. The tracked baseline records the existing five-sample run and the future implementation target.
