---
id: tk-2bd77f
type: task
status: open
priority: medium
title: Compare the sandbox renderer with a matched C implementation
created_at: 2026-12-07T22:51:11Z
updated_at: 2026-12-08T00:51:34Z
created_by: claude
tags: sandbox-showcase, benchmark
depends_on: tk-dc4d07
---

Native game performance and live-authoring speed are reported as two separate numbers. A C implementation of the same rasterizer and the same fixed scene serves as the performance control. It does not compete on live editing.

## Scope
- A C17 renderer in bench/sandbox/reference/ that matches examples/sandbox/render/ operation for operation: same internal resolution, scene, camera path and fixed time steps.
- Frame checksums must match the Zorn frames before any timing counts; a mismatch fails the comparison.
- Measure at 320×180, 640×360, 1280×720 and 1920×1080, with the CPU pinned:
  - uncapped frame throughput;
  - real-time frame times (p50, p95, p99, max);
  - RSS.
- Build both sides with gcc and with clang, as bench/cross-language does.
- Follow bench/docker/README.md: build and measure both sides in the same container on the same CPU.

## Owned Files
- bench/sandbox/reference/
- bench/sandbox/compare.py and bench/sandbox/test_compare.py
- bench/docker/Dockerfile, only if a missing tool must be added

## Acceptance Criteria
- Checksums match along the whole camera path at every resolution.
- The report stores commands, revisions, host metadata, warmups, raw samples and limitations.
- Disabled checks or skipped work on either side invalidate the run.
- `bench/docker/run.sh test` passes with the new tests and no skips.

## Verification
- `python3 -m unittest bench/sandbox/test_compare.py`
- `bench/docker/run.sh test`
- `bench/docker/run.sh --cpu 5 -- python3 bench/sandbox/compare.py --profile matched`

Keep the sandbox original: no names, assets, levels or look of an existing game. New language or platform features need a DESIGN.md §11 amendment that passes §2.3; record any ambiguity with `agenticket comment` on this ticket.

## Log
- 2026-12-07T22:51:11Z [claude] created
- 2026-12-08T00:51:34Z [claude] updated
