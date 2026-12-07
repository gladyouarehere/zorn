---
id: tk-bab7e5
type: task
status: open
priority: high
title: Specify sound reuse of verified work for small edits to large live programs
created_at: 2026-12-07T04:06:15Z
updated_at: 2026-12-07T04:06:15Z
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
