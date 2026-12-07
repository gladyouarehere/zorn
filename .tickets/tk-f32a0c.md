---
id: tk-f32a0c
type: task
status: done
priority: high
title: Requalify the v0.1 release candidate at one post-fix commit
created_at: 2026-12-04T07:11:55Z
updated_at: 2026-12-07T18:34:07Z
created_by: codex
tags: v0.1-audit, release-qualification, pre-v0.2
depends_on: tk-c10d3a, tk-d2563c, tk-a6dc79, tk-96a0fe, tk-983171, tk-c42191, tk-3ab953, tk-00b51b, tk-a881a9, tk-060fa2, tk-a061b5, tk-12ef45, tk-18a66f, tk-d6f45c, tk-2155e6, tk-a2494c, tk-6edbfe, tk-d546b4, tk-c68dca, tk-2d5c09, tk-e6a783, tk-73aac6, tk-15c4d9, tk-254058, tk-783682, tk-205a09, tk-895f3c, tk-b68e6c, tk-32b0e7, tk-c97cfe, tk-4ad2a8, tk-f2b6f7, tk-d16802, tk-ee9e6e, tk-1c9c1b, tk-cae30d, tk-c32d7d, tk-a991b4, tk-4af212, tk-13cdfa, tk-04e1c9, tk-fb8ddf, tk-a353f8, tk-acf62c, tk-4b79c2, tk-ac62b2, tk-f9a2f9, tk-c60c93, tk-4e8f96, tk-9328fb
---

## Requirement
AGENTS.md and DESIGN §§2.3,6–8,10: release evidence must refer to the product that will be the v0.2 baseline. A green inventory is not an end-to-end semantic proof.

## Evidence at f4a3ccd
tests/verification/coverage.md:3,256,274,290 describes aa37689. At f4a3ccd the existing test corpus and source disagree at the ownership/codegen and host/store/CLI handoffs listed in Dependencies; reference checker tests names rather than postconditions (tests/verification/check_evidence.py:15–27).

## Impact and priority
HIGH (pre-v0.2): Without a fresh integrated run, separately correct fixes can still disagree on state, identity, faults or public envelopes. Keep performance targets separate from v0.1 semantics.

## Acceptance Criteria
- Use a single commit containing all prerequisite fixes or explicit design resolutions. Report its hash, clean checkout context, qualified production hosts and independent foreign-UID proof.
- Trace new ownership/codegen oracles through the verified native path; show old/new state, generation, grants, journal prefix and tick after publication failures and rollback, and verify uncertain replies through the real CLI.
- Run runtime/ASan/UBSan and both compilers, locked Cargo/corpus, normal and sanitized E2E and the queue model. Compare counts and skips, not just exit status. Reassess the affected evidence rows and list remaining unverified scope.
- Repeat full benchmarks serially on the reference profile and report rather than gate on performance misses. Capture a release decision and links to the executable postconditions.

## Owned Files
tests/verification/{README,coverage}.md for the future qualification record, existing runtime/compiler/conformance/E2E/bench tooling; no implementation work in this coordination ticket

## Dependencies
tk-c10d3a, tk-d2563c, tk-a6dc79, tk-96a0fe, tk-983171, tk-c42191, tk-3ab953, tk-00b51b, tk-a881a9, tk-060fa2, tk-a061b5, tk-12ef45, tk-18a66f, tk-d6f45c, tk-2155e6, tk-a2494c, tk-6edbfe, tk-d546b4, tk-c68dca, tk-2d5c09, tk-e6a783, tk-73aac6, tk-15c4d9, tk-254058, tk-783682, tk-205a09, tk-895f3c, tk-b68e6c, tk-32b0e7, tk-c97cfe, tk-4ad2a8, tk-f2b6f7, tk-d16802, tk-ee9e6e, tk-1c9c1b, tk-cae30d, tk-c32d7d, tk-a991b4, tk-4af212, tk-13cdfa, tk-04e1c9, tk-fb8ddf, tk-a353f8, tk-acf62c, tk-4b79c2, tk-ac62b2, tk-f9a2f9, tk-c60c93, tk-4e8f96, tk-9328fb

## Related history
Closed tk-b23522, tk-0d14a2 plus the independent audit tickets listed as dependencies. Optional performance improvements and standalone evidence gaps are deliberately not prerequisites.

## Log
- 2026-12-04T07:11:55Z [codex] created
- 2026-12-04T07:11:57Z [codex] updated
- 2026-12-04T18:28:45Z [codex] claimed (ttl=45m, pid=3759047)
- 2026-12-04T18:33:43Z [codex] note: Dependency tk-254058 is closed but e68cc15262 is only on its topic branch. Integrating its existing fix into the isolated release candidate based on 30310c6; runtime/Makefile keeps both the existing history-injection linker wrappers and the quota test wrapper. Initial runs without all prerequisites are not qualification evidence.
- 2026-12-04T18:45:33Z [codex] done: Qualified 5fbf9f393f4c; evidence 4ea670201c on agent/tk-f32a0c-release. Four production profile builds qualified; isolated foreign UID, 302 Cargo tests, both E2E runs (7/0/0), queue model, full benchmark correctness, and evidence checker passed. Guard timing measured on battery and not scored; timings are not release gates.
- 2026-12-07T18:34:07Z [claude] note: Carried over from the committed ticket record of 2026-12-05 (codex), which the shared store lacked: Reconciled the stale open marker with the integrated v0.1 decision 4ea670201c for candidate 5fbf9f393f4c; see tests/verification/README.md, Release candidate (tk-f32a0c). No new qualification.
