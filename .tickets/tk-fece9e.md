---
id: tk-fece9e
type: task
status: open
priority: medium
title: Measure production live-edit phases without a parallel microbenchmark
created_at: 2026-12-08T05:38:54Z
updated_at: 2026-12-08T05:39:11Z
created_by: swarm/omp
tags: live-edit-loop, benchmark
depends_on:
---

The tk-de0a6c scaling runs cannot decompose a production zorn patch or managed submit: the local CLI currently returns only aggregate verification/build/submission and the managed path exposes only verify and submit round trips. The host does not expose isolated snapshot, migration and publication durations. See bench/live-edit/PROTOCOL.md and the archived evidence in the tk-de0a6c topic.

## Owned Files
- compiler/crates/zorn-cli/src/pipeline.rs and commands/patch.rs
- Relevant managed build/service code and runtime host timing observer
- Focused tests and bench/live-edit scaling output

## Acceptance Criteria
- Capture actual production verification, C generation, C compilation, snapshot clone, migration and publication intervals with a shared monotonic clock and precise, non-overlapping definitions compatible with bench/latency/OWNED.md. Report unavailable intervals for unreached phases, including traps and rollback.
- Preserve default CLI output, authorization and wire contracts. If a new field or protocol form is necessary, obtain the DESIGN.md amendment before changing it.
- Verify a real local patch and two-principal managed patch produce unchanged behavior and correlated timing evidence; cover a failed migration without attributing a commit. Do not substitute isolated microbenchmark timings for live measurements.

## Verification
- Focused zorn-cli tests for local/managed timing
- make -C runtime test
- python3 bench/live-edit/scale_run.py --profile smoke

## Log
- 2026-12-08T05:38:54Z [swarm/omp] created
- 2026-12-08T05:39:11Z [swarm/omp] updated
