---
id: tk-a7f6cc
type: task
status: open
priority: high
title: Resolve observed properties to narrowly scoped, verified edits
created_at: 2026-12-07T04:06:15Z
updated_at: 2026-12-07T04:06:15Z
created_by: codex
model: openai-codex/gpt-6.2-astra
tags: live-edit-loop, agent-navigation
depends_on: tk-b770bc, tk-ed92b3
---

Join a frame-bound hit or a structured role/color/region filter to its typed owner. Apply the smallest intended change: one current instance, a shared asset/definition, or a code rule. A globally recolored screenshot must not pass an instance-only request.

## Owned Files
- compiler/crates/al-cli/src/commands/: locate/edit planning and exact-base application
- compiler/crates/al-cli/src/: typed selector and observation bindings
- compiler/crates/al-cli/tests/observation_edits.rs (new)
- skill/agentlang/SKILL.md: indexed edit workflow

## Acceptance Criteria
- No-model client can request left + role + property without a file/line/object ID; return evidence, current value/type, scope, affected owners and only necessary source. Expose ambiguous and unsupported cases without any mutation. State-only updates do not pretend to edit project source.
- For code use ordinary typed patch/verify, exact base and full safeguards; for instance edits recheck object lifetime and preconditions in the same authorized transaction, then trigger the application’s normal redraw. Separate volatile and persisted changes. Managed mode may only propose source changes through its granted interface.
- Prove two lookalikes, two shared materials, deleted/reused instance, stale generation and a newly introduced rule: correct target changes, controls unchanged or explicit refusal, no restart/permission escalation. No hardcoded benchmark task IDs in the resolver.

## Verification
- `cargo test --manifest-path compiler/Cargo.toml -p al-cli --test observation_edits`
- `sh tests/e2e/linux-language/frame-pick.sh`

## Log
- 2026-12-07T04:06:15Z [codex] created
