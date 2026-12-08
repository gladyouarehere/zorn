---
id: tk-5ba7c2
type: bug
status: open
priority: high
title: Make Haiku complete the pinned Grid Runner live-edit trials
created_at: 2026-12-08T12:21:45Z
updated_at: 2026-12-08T12:27:34Z
created_by: swarm/omp
model: openai-codex/gpt-6.1-terra
tags: live-edit-loop, intent-bench, agent-usability
depends_on:
---

The tk-09ee38 low-effort agent qualification used Claude Code 2.1.337 with claude-haiku-5-5, low effort, fresh context per trial, warm index, seed 1 and a frozen 6000 ms deadline. All three trials timed out: wall_color and vertical_dash produced no verified binding or effect, and ambiguous_region did not return the required ambiguity control; 0/2 eligible edits were observed within 1000 ms, 0/1 control passed. All trials had zero dropped inputs, restarts and stalls. See tests/verification/live-edit/haiku-agent/plan.json, trace.json and paired.json. The wall-clock model interval dominated; wait/reasoning attribution was unavailable. The measured runner included the tk-edae0f proxy fix and an uncommitted harness whose exact digest is in the frozen plan.

Acceptance: identify and fix the Zorn authoring environment or tool-loop bottleneck; rerun the same frozen cases once with Claude Code, claude-haiku-5-5 at low effort and fresh sessions, without substituting a stronger model. Report all outcomes and independent observations, passing both the ambiguity control and eligible edits; retain unsuccessful evidence.

Verification: python3 bench/live-edit/agent_run.py --profile low-effort --game grid --seeds 1 --held-out 0 --repeat 1 --timeout-ms 6000 --cases wall_color,ambiguous_region,vertical_dash --rows "" --harness-row claude-code:claude-haiku-5-5:warm --output <new-evidence-dir> ; python3 bench/live-edit/score.py <new-evidence-dir>/plan.json <new-evidence-dir>/trace.json

## Log
- 2026-12-08T12:21:45Z [swarm/omp] created
- 2026-12-08T12:22:10Z [swarm/omp] updated
- 2026-12-08T12:27:34Z [swarm/omp] note: The eligible edit acceptance is the qualification target: each correct effect independently observed in less than 1000 ms; the ambiguity control must also pass within the frozen trial window.
