---
id: tk-adca99
type: bug
status: done
priority: high
title: Translate commit hashes cited in tracked files to the rewritten history
created_at: 2026-12-07T23:30:14Z
updated_at: 2026-12-07T23:30:51Z
created_by: claude
tags: history
depends_on:
---

The history rewrite of 2026-12-07 gave every later commit a new hash, but tracked files still cite 10 old revisions. They are now dangling, and bench/live-edit/grid_baseline.py breaks: it loads its base game source with git show BASE_REVISION.

## Owned Files
- bench/LINUX-APPLICATIONS.md, bench/linux-application-reference.json
- bench/cross-language/{cd,havlak,numeric-verification,startup-size-compile,stream,sysio}-reference-run.json
- bench/cross-language/codegen-study/{attribution,mandelbrot-cpu6,measurement}.json
- bench/cross-language/stream/README.md, bench/cross-language/sysio/README.md
- bench/live-edit/PROTOCOL.md, bench/live-edit/grid_baseline.py

## Acceptance Criteria
- Every cited revision resolves with git cat-file -e REV^{commit} and names the rewritten commit with the same tree.
- The bench unit tests that read these files pass.

## Verification
- python3 -B -m unittest discover -s bench -p test_history.py
- python3 -B -m unittest discover -s bench -p test_linux_application.py
- python3 -B -m unittest discover -s bench/live-edit -p 'test_*.py'

## Log
- 2026-12-07T23:30:14Z [claude] created
- 2026-12-07T23:30:14Z [claude] claimed (ttl=1h)
- 2026-12-07T23:30:51Z [claude] done: Implemented in 0c1b12c on main; bench test_history, test_linux_application and live-edit unit tests pass
