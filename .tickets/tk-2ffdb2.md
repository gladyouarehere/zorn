---
id: tk-2ffdb2
type: task
status: open
priority: medium
title: Add managed two-UID production boundary overhead benchmark
created_at: 2026-12-06T18:18:28Z
updated_at: 2026-12-06T19:55:58Z
created_by: agent
tags: benchmark, managed, security
depends_on:
---

Expand bench/managed_latency.py to quantify the exact overhead of the managed two-UID production boundary (both production host profile and ASan/UBSan host profile) relative to standalone host execution.

Metrics to report:
- RPC state/inspect/tick latency (p50/p95/p99), code-only and migrating patch commit latency, checkpoint write/restore latency, and process RSS.
- Automate comparison reporting in JSON so regressions in privilege-separated dispatch or artifact handoff are visible alongside standalone bench/run.sh.

## Log
- 2026-12-06T18:18:28Z [agent] created
- 2026-12-06T19:45:03Z [agent] updated
- 2026-12-06T19:55:58Z [agent] updated
