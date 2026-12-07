---
id: tk-db70de
type: task
status: open
priority: high
title: Expose authorized navigation on a delegated managed stream without host access
created_at: 2026-12-07T04:06:15Z
updated_at: 2026-12-07T04:06:15Z
created_by: codex
model: openai-codex/gpt-6.2-astra
tags: live-edit-loop, agent-navigation
depends_on: tk-b770bc, tk-45b545
---

Serve the same bounded navigation answers to a delegated agent on its existing stream. Do not copy the CLI operator workflow, forward arbitrary host RPC, or make the agent enumerate artifacts from another cell.

## Owned Files
- compiler/crates/al-cli/src/{managed_wire,managed_service,managed_host}.rs: navigation surface
- compiler/crates/al-cli/src/commands/managed.rs
- tests/e2e/managed/navigation.py (new), qualify.py and README.md

## Acceptance Criteria
- Results identify one published commit and IR; keep queries consistent across concurrent submit, same-IR repair and rollback. Paginate under existing per-message budgets; no native paths, grants, other clients’ objects, writable DB or raw source blob store access.
- Two real UIDs can locate and read only a delegated definition, then use an ordinary exact-base verify/submit. Unbound, stale, oversized or unapproved mutations fail; no exec/tick fallback. Fresh unprivileged user sees no operator filesystem.

## Verification
- `cargo test --manifest-path compiler/Cargo.toml -p al-cli --test managed_wire --test managed_service`
- `make test-managed`

## Log
- 2026-12-07T04:06:15Z [codex] created
