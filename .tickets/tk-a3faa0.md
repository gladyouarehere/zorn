---
id: tk-a3faa0
type: task
status: open
priority: medium
title: Run the compiler release gate after managed verifier reuse
created_at: 2026-12-08T08:47:58Z
updated_at: 2026-12-08T08:47:58Z
created_by: swarm/omp
depends_on: tk-a486d1
---

## Acceptance Criteria
- On a revision containing the integrated tk-a486d1, run the complete compiler release gate without skips and record the revision and result. Investigate or file concrete failures rather than treating a failed run as a pass.
## Verification
- `make test-compiler`

## Log
- 2026-12-08T08:47:58Z [swarm/omp] created
