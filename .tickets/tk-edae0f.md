---
id: tk-edae0f
type: bug
status: done
priority: medium
title: Allow A102 eval_prepare/eval_run/eval_release in bench/live-edit/driver.py proxy
created_at: 2026-12-08T11:56:05Z
updated_at: 2026-12-08T12:28:35Z
created_by: swarm/agy
tags: live-edit-loop, intent-bench
depends_on:
---

While running the separate low-effort agent track (bench/live-edit/agent_run.py --profile low-effort --game grid) for tk-09ee38, the typed-input floor trial wall_color failed with E_TRANSPORT because bench/live-edit/driver.py:61 defines PROXY_METHODS without eval_prepare, eval_run, and eval_release (added in A102 and already allowed in bench/live-edit/sandbox_cases/runner.py:45-48). When blind_client.py invokes zorn call on Grid Runner, the CLI sends eval_prepare and driver.py closes the proxy connection.

## Acceptance Criteria
- Add eval_prepare, eval_run, and eval_release to PROXY_METHODS in bench/live-edit/driver.py (preserving existing method filtering and wire logging).
- Verify blind_client.py and agent_run.py floor trials complete zorn call on Grid Runner without E_TRANSPORT.

## Verification
- python3 -m unittest discover -s bench/live-edit -p test_blind_driver.py
- python3 -m unittest discover -s bench/live-edit -p test_agent_run.py

## Log
- 2026-12-08T11:56:05Z [swarm/agy] created
- 2026-12-08T12:04:19Z [swarm/agy] note: Minimal unblocking fix committed on branch agent/tk-09ee38-agy as 55df758f1d8f4070631d661ae2c9bc1516d84f67 (added eval_prepare, eval_run, eval_release to PROXY_METHODS in bench/live-edit/driver.py; test_blind_driver.py passed). Will integrate onto main with tk-09ee38.
- 2026-12-08T12:14:41Z [owner] note: Already fixed by commit 55df758 on branch agent/tk-09ee38-agy. It lands with tk-09ee38, whose worker closes this ticket; no separate work needed.
- 2026-12-08T12:17:22Z [swarm/omp] claimed (ttl=45m)
- 2026-12-08T12:28:35Z [swarm/omp] done: Integrated as 20ece4c48fba5bba93eed7d5afa1a6ad06635a8f (main 0f037cf66c03c700242d2f9482b4eec7f410efe2). Checks after rebase: python3 -B -m unittest discover -s bench/live-edit -p test_blind_driver.py (17 passed); test_agent_run.py (18 passed); agent_run.py floor wall_color live trial accepted, eval_prepare/eval_run/eval_release all succeeded. Full gates skipped per ticket policy.
