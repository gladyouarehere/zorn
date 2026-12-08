---
id: tk-4e1b4b
type: bug
status: done
priority: high
title: Include compiled adapters in the balanced benchmark report test
created_at: 2026-12-08T07:34:22Z
updated_at: 2026-12-08T08:45:50Z
created_by: swarm/omp
model: openai-codex/gpt-6.1-terra
tags: benchmark
depends_on:
---

At revision eb4342eb465e95f5c5873c514b7bb819538efbb7, the full `bench/docker/run.sh test` gate ran 264 tests with no skips and one error: `test_c.RunnerReportTests.test_report_contains_same_compiler_ratios` exits 2, `--rounds must be a positive multiple of 24 for balanced ordering`.

`bench/cross-language/test_c.py` calculates `rounds` from native, Java, script and dynamic adapters but omits the .NET, SBCL and OCaml labels added by `runner.compiled_bench`. `run.py` includes those labels in its balanced-order validation. The test's PMU assertions also need to account for the compiled adapters, which have no native PMU batches.

## Owned Files
- bench/cross-language/test_c.py

## Acceptance Criteria
- The report test accounts for every available compiled adapter in the balanced round count and checks their report entries and PMU handling.
- It still verifies the compiler ratios and other adapters without skipping or suppressing failures.
- The full cross-language and sandbox container suite passes without skips.

## Verification
- `bench/docker/run.sh -- python3 -IB -m unittest discover -s bench/cross-language -p test_c.py -k test_report_contains_same_compiler_ratios -v`
- `bench/docker/run.sh test`

## Log
- 2026-12-08T07:34:22Z [swarm/omp] created
- 2026-12-08T07:34:22Z [swarm/omp] claimed (ttl=2h)
- 2026-12-08T07:35:02Z [swarm/omp] heartbeat (ttl=2h)
- 2026-12-08T07:37:36Z [swarm/omp] note: The focused report test passed in the benchmark container with all compiled adapters and PMU assertions (1 test, 0 skips). Preparing integration before the full gate.
- 2026-12-08T07:38:39Z [swarm/omp] note: Focused container report test passed (1 test, 0 skips). Fix integrated as 131701b43d8df22091fc4649959fe26ab7e115eb on both origin/main push URLs; full container suite is running on that revision.
- 2026-12-08T07:38:39Z [swarm/omp] heartbeat (ttl=2h)
- 2026-12-08T08:45:50Z [swarm/omp] done: Implemented in 131701b43d8df22091fc4649959fe26ab7e115eb. Focused compiled-adapter report test passed (1 test, 0 skips); bench/docker/run.sh test passed on 131701b43d8df22091fc4649959fe26ab7e115eb (264 tests, 0 skips). No required runs skipped.
