---
id: tk-b770bc
type: task
status: open
priority: high
title: Query running definitions and reference slices without transferring the full program
created_at: 2026-12-07T04:06:15Z
updated_at: 2026-12-07T04:06:15Z
created_by: codex
model: openai-codex/gpt-6.2-astra
tags: live-edit-loop, agent-navigation
depends_on: tk-390235
---

Expose the admitted index and source-slice queries through the standalone CLI and its --json help. A one-function question on a large project must not internally download and parse the complete running IR for each query.

## Owned Files
- compiler/crates/al-cli/src/commands/: query command, source slices and registration
- compiler/crates/al-cli/src/: read-only published index resolver
- tests/projects/live-navigation-contract/ and compiler/crates/al-cli/tests/navigation_cli.rs (new)

## Acceptance Criteria
- Return exact live IR hash, selected definition and bounded canonical context, including read/write/caller pages and reason for each match. Reject mismatched index hashes. Workspace path is optional and trustworthy only against checked matching workspace inputs; always offer canonical source.
- Exercise two live revisions and same IR from different workspace layouts. Negative/ambiguous queries return structured results without modifying state; queries do not block ticks for a whole-index scan. Record bytes read/sent to detect hidden whole-source RPCs.

## Verification
- `cargo test --manifest-path compiler/Cargo.toml -p al-cli --test navigation_cli`

## Log
- 2026-12-07T04:06:15Z [codex] created
