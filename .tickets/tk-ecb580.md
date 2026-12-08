---
id: tk-ecb580
type: task
status: done
priority: medium
title: Attribute owned String construction cost before optimizing UTF-8 again
created_at: 2026-12-08T14:19:11Z
updated_at: 2026-12-08T14:30:58Z
created_by: omp-perf-audit
model: openai-codex/gpt-6.2-astra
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
- 2026-12-08T14:19:27Z [swarm/claude] heartbeat (ttl=2h)
- 2026-12-08T14:20:12Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T14:21:12Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T14:22:12Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T14:23:12Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T14:24:12Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T14:25:12Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T14:26:12Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T14:27:12Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T14:28:08Z [swarm/claude] heartbeat (ttl=90m)
- 2026-12-08T14:28:08Z [swarm/claude] note: Checkpoint: branch agent/tk-ecb580 (uncommitted). agent_host.c gained diagnostic modes fresh/fresh-timed/retained/validate-only/copy-only/copy-fresh (validate op only; default output unchanged); text/text_attribution.py drives them + C++ control; test_text.py TextAttributionCheckTests/TextAttributionTests pass in container. Run 1 (CPU 4, 5x15): 256 KiB valid ASCII fresh 171.7 us vs retained 14.1 us; growth calls 115 us, destroy 4.5 us, 135 vs 0 minor faults; validate-only 10.6, warm copy 4.4. Next: rerun with copy-fresh, document in README.
- 2026-12-08T14:28:12Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T14:29:12Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T14:30:12Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T14:30:58Z [swarm/claude] done: Implemented in a409de5, 26c1447, 00a176e on main. Attribution (attribution-run.json, CPU 4, 5x15): 256 KiB valid ASCII fresh 206.3 us; same-invocation 15 growth calls 135.1 (66%), destroy 5.3 (3%), rest 62.6 (31%); retained capacity 17.7; validate-only 12.5; warm copy 5.3; one fresh 256 KiB block filled 104.9 (65 faults); minor faults 135 fresh vs 0 retained. Growth cost is mostly first-touch faults plus mmap/munmap per domain block. Multilingual: validation 117 of 293 us. 4 KiB C++ control unstable (spread up to 1.35), so order of magnitude only. Checks: test_text.py TextAttributionCheckTests+TextAttributionTests in container (6 OK), text_attribution.py in container 3 runs, agent.py smoke, gcc/clang -Werror host build. Skipped: nine-language text qualification.
