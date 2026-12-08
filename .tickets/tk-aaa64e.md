---
id: tk-aaa64e
type: improvement
status: done
priority: medium
title: Skip proven ASCII words during strict UTF-8 validation without widening a safepoint chunk
created_at: 2026-12-08T14:12:51Z
updated_at: 2026-12-08T14:18:33Z
created_by: omp-perf-audit
model: openai-codex/gpt-6.2-astra
tags: runtime, performance
depends_on:
---

The Linux text corpus validate operation and String checkpoint/reflection reads use zorn_utf8_valid_prefix. It currently inspects each ASCII byte separately. Measure a small candidate that skips whole in-bounds ASCII words, keeping the scalar Unicode decoder and first-invalid offset unchanged. No new symbol imports, alignment assumptions or polling gaps. Accept only if the existing real Zorn text workload on ASCII improves substantially outside the observed spread on a fixed CPU with a stable native control; check multilingual and malformed inputs rather than optimizing an unchecked shortcut. If the screen rejects the candidate, do not ship it.

## Owned Files
runtime/include/zorn_rt.h, runtime/tests/test_string.c, scoped benchmark note in bench/cross-language/text/README.md if measured.

## Verification
Target the runtime string, reflection and checkpoint tests. Include unaligned inputs, short tails, leading/continuation bytes near an 8-byte load boundary and 4096-byte polling boundaries. Use the existing bench/cross-language/text/agent.py cell, fixtures and native peer inside the shared container: small oracle-checked before/after for ASCII, mixed and invalid UTF-8.

## Log
- 2026-12-08T14:12:51Z [omp-perf-audit] created
- 2026-12-08T14:12:51Z [omp-perf-audit] claimed (ttl=75m)
- 2026-12-08T14:18:33Z [omp-perf-audit] done: Integrated be35e4ba197b1f099bfd829084e6f36ad33add38 on main. 256 KiB validate on CPU 3: valid ASCII before/after 213.95/169.52 us, normalized before [1.346,1.556], after [1.145,1.275] vs unchanged C++ control (+0.23%). Valid multilingual 276.31/254.31 us (ranges overlap). Every valid/malformed ASCII/mixed case matched the oracle. 64 KiB CSV and log checksum checks passed (no extrapolation). Runtime test_string, test_reflect, test_zornstate (gcc); clang ASan+UBSan test_string; 46 JSON + 50 reflect + 42 zornstate seed replays; full 6-operation Zorn-only text smoke (gcc); shipped clang bundle with 4 validate cases. No full release, time-based fuzzing, or large performance qualification.
