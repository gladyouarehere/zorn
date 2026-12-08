---
id: tk-a3faa0
type: task
status: cancelled
priority: medium
title: Run the compiler release gate after managed verifier reuse
created_at: 2026-12-08T08:47:58Z
updated_at: 2026-12-08T09:34:57Z
created_by: swarm/omp
depends_on: tk-a486d1
---

## Acceptance Criteria
- On a revision containing the integrated tk-a486d1, run the complete compiler release gate without skips and record the revision and result. Investigate or file concrete failures rather than treating a failed run as a pass.
## Verification
- `make test-compiler`

## Log
- 2026-12-08T08:47:58Z [swarm/omp] created
- 2026-12-08T09:34:57Z [owner] cancel: Cancelled by owner decision: full gates and performance qualifications no longer run per change; they run once at the end on main, and failures found there are filed as bug tickets.
