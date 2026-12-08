---
id: tk-a917ac
type: task
status: cancelled
priority: medium
title: Run the full sanitizer gate after sandbox capture
created_at: 2026-12-08T08:48:57Z
updated_at: 2026-12-08T09:34:59Z
created_by: swarm/omp
tags: verification
depends_on: tk-627f38, tk-64093b
---

## Context
The full sanitizer gate was deferred after sandbox capture commit 512a2c37b337; its focused ASan/UBSan native sandbox test passed.

## Acceptance
The full sanitizer gate completes on a revision containing that commit without ASan, UBSan or leak findings and without counting skipped required cases as passes. Record the tested revision and results.

## Verification
`make asan`

## Log
- 2026-12-08T08:48:57Z [swarm/omp] created
- 2026-12-08T09:05:39Z [swarm/omp] updated
- 2026-12-08T09:05:39Z [swarm/omp] note: This existing gate ticket also covers the combined tk-64093b sandbox picker and its atomic frame-guard prerequisites. Run only on a revision containing the integrated tk-64093b; the owner deferred the full gate in favor of focused checks.
- 2026-12-08T09:34:59Z [owner] cancel: Cancelled by owner decision: full gates and performance qualifications no longer run per change; they run once at the end on main, and failures found there are filed as bug tickets.
