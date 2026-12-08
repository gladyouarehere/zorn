---
id: tk-5ba5fd
type: bug
status: done
priority: medium
title: Prevent benchmark discovery from shadowing the sandbox package
created_at: 2026-12-08T07:09:58Z
updated_at: 2026-12-08T08:45:50Z
created_by: swarm/omp
depends_on: tk-4e1b4b
---

The container benchmark suite now discovers both `bench/cross-language` and `bench/sandbox` in one Python process. At release 4702a317, `bench/docker/run.sh test` ran 240 tests and failed to import `test_parallel` and `test_showcase`: `No module named 'bench.sandbox'; 'bench' is not a package`.

A discovery-only reproduction identifies `bench` as `bench/cross-language/benchgame_dna/bench.py`: importing `benchgame_dna_bench.py` prepends that directory to `sys.path`, shadowing the repository's `bench` namespace package before the sandbox tests are discovered.

## Owned Files
- bench/cross-language/benchgame_dna_bench.py
- bench/cross-language/test_benchgame_dna.py
- bench/sandbox/test_parallel.py
- bench/sandbox/test_showcase.py
- bench/docker/run.sh (only if needed for suite discovery)

## Acceptance Criteria
- Cross-language and sandbox tests are discovered in the same container suite without module-name collisions, import failures or skipped tests.
- The DNA benchmark's existing standalone and test imports still resolve the intended oracle and runner.
- Add a focused regression that exercises the import order which exposed the collision.

## Verification
- `bench/docker/run.sh -- python3 -IB -c 'import unittest; loader = unittest.TestLoader(); loader.discover("bench/cross-language"); loader.discover("bench/sandbox"); assert not loader.errors, loader.errors'`
- `bench/docker/run.sh -- python3 -IB bench/cross-language/test_benchgame_dna.py`
- `bench/docker/run.sh test`

## Log
- 2026-12-08T07:09:58Z [swarm/omp] created
- 2026-12-08T07:09:58Z [swarm/omp] claimed (ttl=30m)
- 2026-12-08T07:10:58Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T07:11:58Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T07:12:58Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T07:13:18Z [swarm/omp] note: Further container diagnosis at 4702a317: with Python -I, combined cross-language discovery does not put the repository root on sys.path; removing the shadowing benchgame_dna directory leaves find_spec("bench") == None. Explicitly inserting the root allows the two sandbox modules to run: 16 tests passed, zero skips.
- 2026-12-08T07:13:21Z [swarm/omp] note: Isolated Python (-I) also omits the repository root, so removing DNA path shadowing alone does not let the sandbox tests import bench.sandbox. I will add the repository root to sys.path in bench/sandbox/test_parallel.py and test_showcase.py before those imports. These two minimal touches outside Owned Files make both combined and sandbox-only discovery work without relying on another test to bootstrap the root.
- 2026-12-08T07:13:58Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T07:14:06Z [swarm/omp] heartbeat (ttl=2h)
- 2026-12-08T07:14:33Z [swarm/omp] updated
- 2026-12-08T07:14:58Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T07:15:58Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T07:15:58Z [swarm/omp] note: Combined isolated discovery passed; standalone DNA tests passed (4 tests, 0 skips); isolated sandbox discovery passed (20 tests, 0 skips); standalone DNA --help passed. Full container suite remains to be run on the committed integrated revision.
- 2026-12-08T07:16:11Z [swarm/omp] heartbeat (ttl=2h)
- 2026-12-08T07:16:54Z [swarm/omp] heartbeat (ttl=2h)
- 2026-12-08T07:16:58Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T07:17:31Z [swarm/omp] note: Integrated as eb4342eb465e95f5c5873c514b7bb819538efbb7 on both origin/main push URLs. Focused checks passed; the full bench/docker/run.sh test gate is running against this exact revision and has not yet reported a result.
- 2026-12-08T07:17:31Z [swarm/omp] heartbeat (ttl=2h)
- 2026-12-08T07:17:58Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T07:18:58Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T07:19:58Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T07:20:58Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T07:21:58Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T07:22:58Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T07:23:58Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T07:24:58Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T07:25:58Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T07:26:58Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T07:27:58Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T07:28:58Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T07:29:58Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T07:30:58Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T07:31:58Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T07:32:58Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T07:33:07Z [swarm/omp] heartbeat (ttl=2h)
- 2026-12-08T07:33:58Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T07:34:22Z [swarm/omp] updated
- 2026-12-08T07:34:22Z [swarm/omp] note: Full container gate on eb4342eb465e95f5c5873c514b7bb819538efbb7: 264 tests, 0 skips, 1 unrelated error in test_c.RunnerReportTests.test_report_contains_same_compiler_ratios (compiled adapters omitted from balanced round count). Filed tk-4e1b4b as the blocking fix. DNA and sandbox discovery/tests passed.
- 2026-12-08T07:34:58Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T07:35:02Z [swarm/omp] heartbeat (ttl=2h)
- 2026-12-08T07:35:58Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T07:36:58Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T07:37:58Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T07:38:39Z [swarm/omp] note: Blocking report-test fix integrated as 131701b43d8df22091fc4649959fe26ab7e115eb; its focused container test passed. Rerunning the full container suite on that revision.
- 2026-12-08T07:38:39Z [swarm/omp] heartbeat (ttl=2h)
- 2026-12-08T07:38:58Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T07:39:58Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T07:40:58Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T07:41:58Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T07:42:58Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T07:43:58Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T07:44:58Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T07:45:58Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T07:46:58Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T07:47:58Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T07:48:58Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T07:49:58Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T07:50:58Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T07:51:58Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T07:52:58Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T07:53:58Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T07:54:58Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T07:55:58Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T07:56:58Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T07:57:58Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T07:58:58Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T07:59:58Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T08:00:58Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T08:01:58Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T08:02:58Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T08:03:58Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T08:04:58Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T08:05:58Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T08:06:58Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T08:07:58Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T08:08:58Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T08:09:58Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T08:10:58Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T08:11:58Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T08:12:58Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T08:13:58Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T08:14:58Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T08:15:58Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T08:16:58Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T08:17:58Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T08:18:58Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T08:19:58Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T08:20:58Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T08:21:58Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T08:22:58Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T08:23:58Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T08:24:58Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T08:25:58Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T08:26:58Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T08:27:58Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T08:28:58Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T08:29:58Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T08:30:58Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T08:31:58Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T08:32:58Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T08:33:58Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T08:34:58Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T08:35:58Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T08:36:58Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T08:37:58Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T08:38:58Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T08:39:58Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T08:40:58Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T08:41:58Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T08:42:58Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T08:43:58Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T08:44:58Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T08:45:50Z [swarm/omp] done: Implemented in eb4342eb465e95f5c5873c514b7bb819538efbb7; blocker fixed in 131701b43d8df22091fc4649959fe26ab7e115eb. Combined discovery passed, standalone DNA tests passed (4 tests, 0 skips), isolated sandbox tests passed (20 tests, 0 skips), standalone DNA --help passed, and bench/docker/run.sh test passed on 131701b43d8df22091fc4649959fe26ab7e115eb (264 tests, 0 skips). No required runs skipped.
