---
id: tk-de0a6c
type: task
status: open
priority: high
title: Exercise production live edits on the large corpus and quantify where the second goes
created_at: 2026-12-07T04:07:28Z
updated_at: 2026-12-07T04:07:28Z
created_by: codex
model: openai-codex/gpt-6.2-astra
tags: live-edit-loop, intent-bench
depends_on: tk-766373, tk-ff1a53, tk-3d5448, tk-db70de
---

Run the same blind instance, code and layout-changing operations at increasing compiled sizes against live processes. Use the managed two-principal route for supported source edits and local operator mode separately. This establishes a baseline even before incremental optimizations land.

## Owned Files
- bench/live-edit/scale_run.py, scale-results schema/config and tests (new)
- bench/live-edit/PROTOCOL.md: scaling profile

## Acceptance Criteria
- For small/100k/1M real checked lines measure cold index, warm query, local body edit, high-fanout edit, migration and lookup after index invalidation. Report the full timing decomposition, transfer bytes, affected definitions, peak RSS/disk, missed frames/input and cold vs warm caches. Cross-check migration phase definitions against tk-d9c714, do not reproduce its microbench.
- A new query must not load all source into the agent context. Cold complete validation is the correctness control. Both small-scope and recompilation-heavy cases must report actual correct behavior in the same process, with stale-base and resource-pressure refusals scored.
- Record unsupported/failed tiers, limits, costs of building the index and number of successful ≤1 s edits, by class. Keep resource-intensive profiles separate from normal CI; no target adjusted after the run.

## Verification
- `python3 bench/live-edit/scale_run.py --profile smoke`
- `python3 bench/live-edit/scale_run.py --profile million`

## Log
- 2026-12-07T04:07:28Z [codex] created
