---
id: tk-c86e2b
type: task
status: open
priority: medium
title: Run the runtime compiler matrix after sandbox capture
created_at: 2026-12-08T08:48:57Z
updated_at: 2026-12-08T08:48:57Z
created_by: swarm/omp
tags: verification
depends_on: tk-627f38
---

## Context
The runtime compiler-matrix gate was deferred after sandbox capture commit 512a2c37b337. Strict C17 syntax checks under GCC and Clang passed, but those are not full runtime test builds.

## Acceptance
Both GCC and Clang are present and each complete runtime test build and applicable tests pass under strict C17. Record the versions, revision and results; a missing compiler or skipped required case is not a pass.

## Verification
`make -C runtime check-compilers`

## Log
- 2026-12-08T08:48:57Z [swarm/omp] created
