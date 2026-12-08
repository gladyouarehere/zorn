---
id: tk-ecb580
type: task
status: in_progress
priority: medium
title: Attribute owned String construction cost before optimizing UTF-8 again
created_at: 2026-12-08T14:19:11Z
updated_at: 2026-12-08T14:19:12Z
created_by: omp-perf-audit
model: openai-codex/gpt-6.2-astra
claimed_by: swarm/claude
claimed_host: host-8e5fd4159b34
claim_token: a15312f1
claimed_at: 2026-12-08T14:19:12Z
lease_until: 2026-12-08T14:49:12Z
tags: performance, bench
depends_on: tk-aaa64e
---

Evidence: with the checked word validator, the existing 256 KiB valid ASCII cell step took 169.52 us and 15 domain growths. An otherwise identical buffer with an illegal last byte measured 10.34 us and no growth; it never constructs the owned String. This is not yet a measurement of allocation cost. Record how much time is validation, growing the destination, and copying, using the existing real text cell and an explicitly labelled retained-capacity control. Keep the fresh owned String as the real end-to-end result. No language/runtime/API change in this measurement ticket.

## Owned Files
bench/cross-language/text/ (focused measurement and its scoped oracle check; use existing agent.build/sample, allocator instrumentation and fixtures), bench/cross-language/test_text.py if needed. No production changes.

## Acceptance
One documented short command runs only the affected cases in the shared container on one pinned CPU. Capture paired fresh vs retained-capacity times and per-invocation growth counts, a validate-only control, stable native control, and independent expected results for 4 KiB and 256 KiB ASCII and multilingual text, valid and malformed at the end. Warm once before measuring retained capacity, do not include building or input I/O in step time. Keep outputs and quotas equivalent or label where the control is deliberately diagnostic only; do not subtract unrelated medians and call the difference allocator time. Reject inconsistent checksums. Finish with measured attribution or an explicit inconclusive result, not a proposal for a new ABI.

## Verification
Run only the new focused oracle test and the short container command. Keep the longer nine-language text qualification out of the iteration loop.

## Log
- 2026-12-08T14:19:11Z [omp-perf-audit] created
- 2026-12-08T14:19:12Z [swarm/claude] claimed (ttl=30m)
