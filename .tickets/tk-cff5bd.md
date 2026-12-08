---
id: tk-cff5bd
type: task
status: cancelled
priority: medium
title: Run the sanitizer-host managed release gate after verifier reuse
created_at: 2026-12-08T08:47:58Z
updated_at: 2026-12-08T09:34:57Z
created_by: swarm/omp
depends_on: tk-a486d1
---

## Acceptance Criteria
- On a revision containing the integrated tk-a486d1, run the complete two-principal managed release gate with the ASan/UBSan production host, without skips or sanitizer findings. Record the revision and JSON report; investigate or file failures.
## Verification
- `make -C runtime BUILD=build/asan SANITIZE="-fsanitize=address,undefined -fno-omit-frame-pointer -g -O1" all`
- `ZORN_HOST=runtime/build/asan/zorn-host make test-managed`

## Log
- 2026-12-08T08:47:58Z [swarm/omp] created
- 2026-12-08T09:34:57Z [owner] cancel: Cancelled by owner decision: full gates and performance qualifications no longer run per change; they run once at the end on main, and failures found there are filed as bug tickets.
