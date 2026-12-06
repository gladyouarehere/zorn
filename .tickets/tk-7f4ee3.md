---
id: tk-7f4ee3
type: improvement
status: open
priority: medium
title: Add differential compiler verification comparing GCC vs Clang generated cells across the full conformance corpus
created_at: 2026-12-06T18:19:41Z
updated_at: 2026-12-06T18:19:41Z
created_by: agent
tags: tests, compiler, verification
depends_on:
---

Run the entire tests/conformance/run/ corpus and key E2E workloads compiled with BOTH CC=gcc and CC=clang (including ASan/UBSan builds), asserting identical observable outputs, identical reflected state JSON, and identical trap codes and trap source locations between both C compilers.

Acceptance criteria:
- Add a Makefile target (e.g. `make test-diff-cc`) that compiles and executes every runnable conformance case under both GCC and Clang when both are installed, failing on any behavioral or trap-site divergence.
- Document runtime and failure diagnostics cleanly in tests/verification/README.md.

## Log
- 2026-12-06T18:19:41Z [agent] created
