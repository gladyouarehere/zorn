---
id: tk-73de7f
type: bug
status: done
priority: high
title: Accept sandbox capture metadata that actually fits the mailbox
created_at: 2026-12-08T14:01:40Z
updated_at: 2026-12-08T14:07:00Z
created_by: omp-capture-audit
model: openai-codex/gpt-6.1-terra
tags: runtime, capture, confirmed
depends_on:
---

runtime/src/capture.c charges worst-case escaping, inactive variants and maximum-width scalars instead of bytes actually serialized. For example, 28 distinct 200-byte ASCII model names fit the 16 KiB raw text and 32 KiB JSON envelopes, but the names alone are charged over 33 KiB. Picking can lose an ordinary captured frame. Enforce the encoded 32 KiB metadata limit during serialization; do not generate or publish oversized metadata and do not weaken observation gates. Preserve normal JSON writer behavior for other consumers. Check fitting ordinary metadata and excess after escaping, including the exact limit.

## Owned Files
runtime/src/capture.c, runtime/src/json.c, runtime/include/zorn_json.h, their directly relevant runtime/tests/.

## Verification
The corresponding individual runtime test binaries, including a capture regression and JSON byte-limit boundaries.

## Log
- 2026-12-08T14:01:40Z [omp-capture-audit] created
- 2026-12-08T14:01:40Z [omp-capture-audit] claimed (ttl=75m)
- 2026-12-08T14:07:00Z [omp-capture-audit] updated
- 2026-12-08T14:07:00Z [omp-capture-audit] done: Integrated 5173464; checks: make -C runtime -j4 build/tests/test_json build/tests/test_window, then both binaries. Exact, escaped over-limit, and fitted capture cases passed. No full release gate.
