---
id: tk-d785ba
type: task
status: open
priority: high
title: Freeze and score intent-to-observed-effect latency before the target is known
created_at: 2026-12-07T04:07:28Z
updated_at: 2026-12-07T04:07:28Z
created_by: codex
model: openai-codex/gpt-6.2-astra
tags: live-edit-loop, intent-bench
depends_on:
---

bench/linux_application.py starts the HTTP edit timer after writing the ready-made patch; grid input-to-pixel is another interval. Add an executable measurement contract for the whole live authoring loop; retain these existing controls rather than relabelling them.

## Owned Files
- bench/live-edit/PROTOCOL.md, score.py, test_score.py and report fixtures (new)
- bench/LINUX-APPLICATIONS.md: distinguish the three tracks

## Acceptance Criteria
- Time from arrival of a blind user request through first independently observed correct effect in the same live session. Capture monotonic request, correct target binding, patch ready, verification/build, commit and presented pixel/audio/gameplay event. Record scheduled-effect delay separately, agent wait/reasoning in total, clock source and observer lag.
- Primary score: correct effects within 1000 ms / all eligible unambiguous tasks, by task class. Warm target resolution p95 <50 ms; retain p50/p95/p99/max, success/ambiguity rate, stalls/dropped input, bytes read/returned, tool calls, RSS and index build/update cost. No failure/timeout dropped, no averaging state knobs with code or schema changes.
- Schema distinguishes no-model structured requests, low-effort natural-language agents and matched native game throughput; cold/no index, warm index and post-edit invalidation are different rows. Pin revisions, settings, hardware, seeds and permissions. Independent scorer rejects wrong scope, restart, false visible ACK, missing samples and failed-control changes.

## Verification
- `python3 -m unittest discover -s bench/live-edit -p test_score.py`

## Log
- 2026-12-07T04:07:28Z [codex] created
