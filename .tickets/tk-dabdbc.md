---
id: tk-dabdbc
type: bug
status: done
priority: high
title: Grid Runner window worker is lost in about half of sessions started directly at the tick period
created_at: 2026-12-07T12:17:31Z
updated_at: 2026-12-07T20:57:27Z
created_by: swarm/claude
model: claude-opus-5-5
tags: live-edit-loop, display
depends_on:
---

On origin/main 1533ab5 (after c3b0627 changed providers/window/window.c), `bench/live-edit/grid_baseline.py` cannot start a trial: `Game.__init__` runs `game-x11 DISPLAY XVFB_PID find` right after `agentlang run --detach --tick-ms 100`, and find exits 1 ('game window, input, or pixel did not match') every 5 s indefinitely (12 consecutive tries, 60 s). The window is not created at all meanwhile (XQueryTree of the root shows no children). Opening and immediately closing one plain AF_UNIX connection to /tmp/.X11-unix/X<N> makes the 320x240 'agentlang' window appear within 0.1 s, and the next find succeeds; sleeping 3 s between finds does not help. tests/e2e/linux-language/game.sh (paused start + tick 1) still passes.

Repro: python3 bench/live-edit/grid_baseline.py --profile smoke (fails at the first reference replay), or construct grid_baseline.Game for examples/grid-runner/game.al.

Expected: the provider's SDL worker creates and maps the window without depending on an unrelated X client connection; find succeeds within its 5 s search.

Acceptance: grid_baseline.py --profile smoke reaches its trials without any wake-up; remove the documented display-socket wake-up in bench/live-edit/driver.py (Run.prepare) once fixed.
Verification: python3 bench/live-edit/grid_baseline.py --profile smoke; sh tests/e2e/linux-language/game.sh

## Log
- 2026-12-07T12:17:31Z [swarm/claude] created
- 2026-12-07T12:22:34Z [agent] updated
- 2026-12-07T12:22:34Z [swarm/claude] note: Correction after more sessions: the display-socket connection was a coincidence. With grid_baseline.Game (run --detach --tick-ms 100, then find), about half of the sessions never get a window: the provider's forked worker for the game connection is gone (no child process), window.log is empty, yet the game reports display_error 0, closed false, frames 1 (the first present was accepted). Starting --paused, tick 1, find, then resume (as game.sh does) succeeded 6/6. bench/live-edit/driver.py uses that sequence (GridGame.__init__); grid_baseline.py still starts at the tick period and hits the loss. Likely a provider worker exit between open and the first frames when ticks start immediately; window.c serve() returns silently on several paths.
- 2026-12-07T14:41:59Z [claude] note: Possibly the same loss seen from tests/e2e/linux-language/guide.sh: in a make test run on 2026-12-07 (tk-f1dead integration tree, load average about 30 on 16 CPUs, power-saver profile) the linux-game block printed 'Game: game-483662' and then 'game window, input, or pixel did not match' at the first pixel check. An immediate rerun of guide.sh on the same tree passed in 189 s. The tree contains the trace-only window.c changes of tk-915e6c on top of main's frame transport.
- 2026-12-07T20:00:43Z [claude] updated
- 2026-12-07T20:00:43Z [claude] note: No longer intermittent: tests/e2e/linux-language/guide.sh printed 'Game: game-<pid>' and then 'game window, input, or pixel did not match' in both make test and make asan of clean origin/main af7527f (load about 5 on 16 CPUs), and in 4 more runs on a 00dab8e-based tree (one inside make asan, three standalone, two of them with the ASan host). It now blocks make test and make asan on every branch, so the priority is raised to high. The render.sh failure that used to accompany it is fixed on main (tk-2ac910).
- 2026-12-07T20:00:43Z [claude] claimed (ttl=2h)
- 2026-12-07T20:36:02Z [claude] note: Root cause confirmed as tk-b640f3. An instrumented provider logging the arena header at open validation, run under tests/e2e/linux-language/guide.sh (game started directly at --tick-ms 100), printed 'magic_ok=1 proto=2 cap_ok=1 seq=1 done=0' then 'open result=71' in 3 of 3 failing runs: the game's first present landed before the forked worker validated the arena, the worker sent EPROTO and exited (silently, so window.log stays empty). Paused start + tick 1 hid it because no frame is queued before the open is taken. Fix in 0dc7e07 on agent/tk-dabdbc-window-worker: al_window_rx_open (providers/window/frame.h) accepts host seq up to AL_WINDOW_SLOTS (done must still be 0) and consumes queued frames from 1. GridGame in bench/live-edit/driver.py now starts at the tick period like grid_baseline.py (the display-socket wake-up in Run.prepare was already gone). Regression check in frame-transport.sh.
- 2026-12-07T20:36:07Z [claude] heartbeat (ttl=1h)
- 2026-12-07T20:57:27Z [claude] done: Fixed in 0dc7e07 on main, same root cause as tk-b640f3. An instrumented provider logged seq=1 done=0 then open result=71 in 3 of 3 guide.sh runs on the old tree: the game's first present reached the arena before the forked worker validated it, and the worker exited without logging. With the fix, guide.sh passed 5 of 5 plus 3 of 3 under CPU contention; grid_baseline.py --profile smoke reached all trials; bench/live-edit/driver.py now starts directly at the tick period (smoke: 0 retries). make test and make asan pass.
