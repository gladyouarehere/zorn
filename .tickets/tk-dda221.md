---
id: tk-dda221
type: task
status: open
priority: medium
title: Add durable store journal inspector and time-travel state diff tool
created_at: 2026-12-06T18:19:41Z
updated_at: 2026-12-06T19:55:59Z
created_by: agent
tags: tooling, debugging, durability
depends_on:
---

Add an offline read-only inspection and state-diff command for durable checkpoint/journal directories produced by runtime/src/store.c, allowing developers and agents to list commits, inspect reflected state at any checkpoint, and produce structured JSON diffs between two generations.

Acceptance criteria:
- Verify read-only safety (never mutates store files), validate checkpoint CRCs and lineage hashes, and support `--json` structured output per DESIGN.md §8.3.

## Log
- 2026-12-06T18:19:41Z [agent] created
- 2026-12-06T19:45:00Z [agent] updated
- 2026-12-06T19:55:59Z [agent] updated
