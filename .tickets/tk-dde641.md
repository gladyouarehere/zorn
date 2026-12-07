---
id: tk-dde641
type: bug
status: done
priority: medium
title: Game input-to-visible tail reaches ~65 ms under concurrent load and can miss the 50 ms p95 budget
created_at: 2026-12-06T08:05:50Z
updated_at: 2026-12-06T18:43:30Z
created_by: claude
model: claude-opus-5-5
tags: performance, game, flaky
depends_on:
---

In the first Linux 1.0 release run (tk-64cf92, candidate 85f8c8d) sh tests/e2e/linux-language/perf.sh reported game_input_to_present_ms median 16.0, p95 63.8, max 66.2 over 24 samples: two samples near 64-66 ms, so the nearest-rank p95 missed the 50 ms budget of bench/LINUX-APPLICATIONS.md. Load average was about 6 from concurrent agent builds; perf.sh pins the benchmark and all its children (Xvfb, window provider, host, X11 oracle) to one CPU. Five standalone reruns at load about 2 had p95 16.2-16.4 ms and max <= 16.8 ms; the published reference run also records a 65.97 ms maximum. The ~48 ms excess is about three 16 ms poll periods of providers/window/window.c:120. Expected: explain the tail (scheduling on the pinned CPU, provider poll/redraw loop, or oracle processes) and either remove it or document the load condition under which the budget holds. Check: perf.sh under a parallel make -j16 build meets game_input_to_present_p95_ms in 5 consecutive runs, or the documented condition is recorded in bench/LINUX-APPLICATIONS.md.

## Log
- 2026-12-06T08:05:50Z [claude] created
- 2026-12-06T08:57:40Z [codex-tk-dde641] claimed (ttl=45m)
- 2026-12-06T09:01:56Z [codex-tk-dde641] note: The X11 pixel oracle sleeps 50 ms after a mismatched frame; a private-Xvfb check painted the expected pixel while that retry sleep was active and observed 52.04, 52.39 and 52.08 ms versus 1.78 ms with the pixel already present. The old runs have no stage timestamps, so this mechanism is consistent with but does not prove the cause of those specific outliers. Documented the observed standalone/load conditions and the absence of a concurrent-load guarantee in bench/LINUX-APPLICATIONS.md; the historical release record links there.
- 2026-12-06T09:05:43Z [codex-tk-dde641] done: Documented the observed load condition and 50 ms pixel-oracle retry in integrated commit 584f1b3c0f023601dfe246bd5ed63521a6d4bc05. Private Xvfb check: immediate 1.24 ms, delayed pixel 52.59/52.90/52.17 ms; p95 rank for 24 samples checked. Historical outliers have no stage timestamps.
- 2026-12-06T18:43:30Z [agent] note: Fixed the 50 ms pixel-wait retry sleep in tests/e2e/linux-language/game-x11.c (reduced to 1 ms over 5000 iterations, same 5 s timeout) and installed XSetErrorHandler across X11 helpers in commit db0f93e; verified perf.sh (game_input_to_present_ms median 15.83 ms, p95 16.41 ms, max 16.95 ms), make test (9/9), and make asan (9/9).
