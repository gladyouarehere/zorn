---
id: tk-2c3eb8
type: bug
status: done
priority: medium
title: Fix suite-level skip diagnostics in tests/e2e/run.sh and add sound-playback preflight checks to release.sh
created_at: 2026-12-06T18:23:54Z
updated_at: 2026-12-07T08:08:11Z
created_by: agent
tags: tests, e2e, release
depends_on:
---

Two release-gate observability bugs exist in the E2E runner:
1. When any individual script under tests/e2e/linux-language/ exits 77 (skip), tests/e2e/linux-language/run.sh propagates exit 77 for the entire suite, and tests/e2e/run.sh (lines 37-39) prints only `$(tail -n 1 "$log")` — which is the PASS line of the last script, hiding which script actually skipped.
2. tests/e2e/linux-language/sound-playback.sh (lines 5-8) skips if dbus-run-session, pipewire, pipewire-pulse, wireplumber, pactl, or parec is missing, but release.sh preflight() (lines 92-107) does not check for those tools upfront.

Acceptance criteria:
- Report the exact skipped sub-script name and skip reason in tests/e2e/linux-language/run.sh and tests/e2e/run.sh.
- Add the missing audio-session tool checks to release.sh preflight() so missing prerequisites fail immediately instead of halfway through a release run.

## Log
- 2026-12-06T18:23:54Z [agent] created
- 2026-12-07T07:57:35Z [omp] claimed (ttl=45m)
- 2026-12-07T08:08:11Z [omp] done: Integrated caff140bd6 into origin/main. Passed shell syntax checks and the four focused runner regressions, including each missing audio prerequisite. Full make test/asan not run.
