---
id: tk-ff1a53
type: task
status: done
priority: high
title: Generate playable, reachable 100k- and million-line game workloads for blind edits
created_at: 2026-12-07T04:07:28Z
updated_at: 2026-12-07T05:50:53Z
created_by: codex
model: openai-codex/gpt-6.2-astra
tags: live-edit-loop, intent-bench
depends_on: tk-8484f2, tk-2d7f98
---

Extend the multi-module scaling generator rather than duplicating its 500–50k compiler benchmark. Generate a genuinely connected large game project with rendering, scene state, simulation rules and dependencies. Keep a reproducible manifest/seed, not megabytes of checked-in filler.

## Owned Files
- bench/live-edit/corpus.py, test_corpus.py and corpus-seeds/ (new)
- bench/check_scaling.py: extract reusable generator pieces only

## Acceptance Criteria
- Produce small, ≥100,000 and ≥1,000,000 nonblank noncomment agentlang source-line tiers. Include typed call/reference fan-out, same-role objects with shared materials, transitive libraries and ambiguous candidates. No padding with dead files, repeated comments, unused declarations or asset bytes; report compiled declarations, reachable subgraphs, exercised subsystems, live-state bytes and source/index bytes separately.
- Drive multiple deterministic input paths so edits at depth in different subsystems change independently observable output. Different seeds move targets without leaking gold identifiers to the agent. Re-running a seed reproduces program and workload digests.
- Distinguish source generated, checked/compiled, live, and index-only tiers. Failure at a real tool/resource limit is recorded with its stage; never silently downsize or label a synthetic file search as a million-line live edit.

## Verification
- `python3 -m unittest discover -s bench/live-edit -p test_corpus.py`
- `python3 bench/live-edit/corpus.py --tier small --verify`
- `python3 bench/live-edit/corpus.py --tier million --verify`

## Log
- 2026-12-07T04:07:28Z [codex] created
- 2026-12-07T05:36:45Z [swarm/codex] claimed (ttl=30m)
- 2026-12-07T05:37:46Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T05:38:46Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T05:39:46Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T05:40:46Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T05:41:46Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T05:42:46Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T05:43:46Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T05:44:46Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T05:45:46Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T05:46:46Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T05:47:46Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T05:48:46Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T05:49:46Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T05:50:46Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T05:50:52Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T05:50:53Z [agent] done: 38238a1c51ed Implemented a reproducible terminal game corpus with transitive libraries, a source-reference index, and separate rendering and scoring workloads. Five unit tests passed. The 1,041-line and 110,200-line tiers passed static checking, native builds, deterministic replays, and both live patches. A terminal smoke test collected both crystals and advanced to the next room. The 1,100,299-line tier passed static checking and recorded the 120-second native build timeout.
