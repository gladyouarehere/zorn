---
id: tk-4dc94d
type: task
status: done
priority: medium
title: Require synchronization of the primary main checkout at publication boundaries
created_at: 2026-12-09T12:47:40Z
updated_at: 2026-12-09T12:58:09Z
created_by: agent
depends_on:
---

Document the local main fast-forward and clean handoff in AGENTS.md and DESIGN.md. Explain the dirty checkout refusal, preservation of staged and untracked work, and reporting a blocked sync. No destructive synchronization. Verify the rule against an independent checkout and inspect Markdown whitespace.

## Log
- 2026-12-09T12:47:40Z [agent] created
- 2026-12-09T12:47:40Z [main-sync] claimed (ttl=45m)
- 2026-12-09T12:48:29Z [main-sync] release: Sync rule drafted in AGENTS.md and DESIGN.md on workflow/main-checkout-sync; whitespace check passed and a clean independent main fast-forwarded. Primary checkout at 1ab6957 refuses a lossless fast-forward to e4369c0 due to overlapping local changes, including two README merge regions. No primary edits or publication; preserve index, working and untracked files pending owner reconciliation.
- 2026-12-09T12:57:16Z [main-sync] claimed (ttl=45m)
- 2026-12-09T12:58:09Z [main-sync] done: Integrated cde2bebe47. Primary main was safely fast-forwarded by 299 commits with a verified private snapshot and newer shared tickets retained. Confirmed an independent fresh worktree, Markdown whitespace and the installed general FFI example (42).
