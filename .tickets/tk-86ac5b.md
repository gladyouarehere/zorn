---
id: tk-86ac5b
type: task
status: open
priority: medium
title: Run the root sanitizer gate after managed verifier reuse
created_at: 2026-12-08T08:47:58Z
updated_at: 2026-12-08T08:47:58Z
created_by: swarm/omp
depends_on: tk-a486d1
---

## Acceptance Criteria
- On a revision containing the integrated tk-a486d1, run the complete root ASan/UBSan gate without skips or sanitizer findings. Record the revision and result; investigate or file failures.
## Verification
- `make asan`

## Log
- 2026-12-08T08:47:58Z [swarm/omp] created
