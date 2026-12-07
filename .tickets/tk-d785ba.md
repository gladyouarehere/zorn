---
id: tk-d785ba
type: task
status: done
priority: high
title: Freeze and score intent-to-observed-effect latency before the target is known
created_at: 2026-12-07T04:07:28Z
updated_at: 2026-12-07T10:40:27Z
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
- 2026-12-07T05:06:30Z [swarm/claude] claimed (ttl=30m)
- 2026-12-07T05:07:31Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T05:08:26Z [agent] release: Swarm stopped before completion. Inspect the worker log and registered branch.
- 2026-12-07T10:20:12Z [swarm/codex] claimed (ttl=30m)
- 2026-12-07T10:21:14Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T10:22:14Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T10:23:14Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T10:24:14Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T10:25:14Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T10:26:14Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T10:27:14Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T10:28:14Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T10:29:14Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T10:29:27Z [swarm/codex] note: Implemented the v1 frozen plan and independent trace scorer in the registered worktree. The focused Python tests pass. Container checks: bench/docker/run.sh test and bench/docker/run.sh -- python3 -B -m unittest discover -s bench/live-edit -p test_score.py.
- 2026-12-07T10:30:14Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T10:31:14Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T10:32:14Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T10:33:14Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T10:34:14Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T10:35:14Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T10:36:14Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T10:37:14Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T10:38:14Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T10:39:14Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T10:40:14Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T10:40:27Z [swarm/codex] done: Implemented in 40e45fa on main. Passed 19 scorer tests on the host and in the benchmark container, 8 Linux application benchmark tests, and Ruff. The fixtures are synthetic.
