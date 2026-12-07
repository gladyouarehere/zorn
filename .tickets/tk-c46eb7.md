---
id: tk-c46eb7
type: task
status: done
priority: high
title: Port AWFY Richards macro-benchmark (OS scheduler simulation) across languages
created_at: 2026-12-06T18:17:01Z
updated_at: 2026-12-07T01:21:28Z
created_by: agent
tags: benchmark, awfy, cross-language
depends_on:
---

Port the Are We Fast Yet? Richards macro-benchmark (OS kernel task scheduler simulation, verified oracle queueCount == 2322 and holdCount == 928) into bench/cross-language/.

Requirements:
- Model the 6 task states, packet queues, and polymorphic handler dispatch faithfully in richards.al using PayloadEnum + Arena<T>/Handle<T> (without hardcoding schedule shortcuts).
- Compare against upstream C++, Rust, Java, Go, Node.js, and Python on steady-state runtime, branch-miss counters, and memory footprint.

## Container verification
Run `bench/docker/run.sh test` (zero skips) and the affected workload via `bench/docker/run.sh --cpu N -- COMMAND ...`. Build and run agentlang and all comparison languages in that same container. Add missing SDKs and dependencies to `bench/docker/Dockerfile` in this ticket, not to the host.

## Log
- 2026-12-06T18:17:01Z [agent] created
- 2026-12-06T19:44:59Z [agent] updated
- 2026-12-06T19:55:58Z [agent] updated
- 2026-12-06T23:06:38Z [codex] updated
- 2026-12-07T00:28:11Z [herdr-tk-c46eb7] claimed (ttl=1h)
- 2026-12-07T00:30:29Z [herdr-tk-c46eb7] note: The pinned AWFY sources use idle count 10000 and verify 23246 queued / 9297 held. The requested 2322 / 928 oracle is the 1000-idle-iteration variant; the comparison will adapt those constants consistently in temporary reference copies and document the difference.
- 2026-12-07T00:40:49Z [herdr-tk-c46eb7] heartbeat (ttl=1h)
- 2026-12-07T00:44:33Z [herdr-tk-c46eb7] note: Implemented scheduler and all seven comparison adapters in the registered worktree. The targeted container test passed at 1000 and 10000 idle iterations, and a PMU-enabled smoke run returned both counters for every language. Full suite is running; origin/main advanced with Go benchmark changes, which must be merged and retested before integration.
- 2026-12-07T00:46:54Z [herdr-tk-c46eb7] note: The initial full container suite passed 27 tests with no skips. Ticket commit 5647589 is pushed to both remotes; current main was merged as af83c0d with the documentation conflict resolved. Running the full suite again on the merged tree before a pinned PMU comparison and integration.
- 2026-12-07T00:55:26Z [herdr-tk-c46eb7] note: Merged Go benchmark revision af83c0d passed the complete container suite: 31 tests, zero skips. Subsequently merged the newer Json benchmark as 1790d46; both merges are pushed on the ticket branch, and the complete suite is running again.
- 2026-12-07T01:03:36Z [herdr-tk-c46eb7] heartbeat (ttl=1h)
- 2026-12-07T01:19:49Z [herdr-tk-c46eb7] note: The scaling-sweep merged revision 32a8e7e passed bench/docker/run.sh test --cpu 0: 39 tests, zero skips. A 14-round CPU 5 PMU comparison with 100 timed samples per language passed; the report was committed in 9b17cf3. Main advanced at integration, so the independent memory benchmark was merged in 6b7b2e0 and targeted memory/Richards tests are running.
- 2026-12-07T01:21:28Z [herdr-tk-c46eb7] done: Implemented in 5647589, measurements in 9b17cf3, integrated to both main remotes at 6b7b2e0. Passed bench/docker/run.sh test --cpu 0 (39 tests, zero skips); after the independent memory merge, passed 6 targeted memory and Richards tests with zero skips. Passed bench/docker/run.sh --cpu 5 --pmu -- python3 -IB bench/cross-language/richards_bench.py /opt/awfy --cpu 5 --branch-counters (14 rounds, 100 samples per language).
