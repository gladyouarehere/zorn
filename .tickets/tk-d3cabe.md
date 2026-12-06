---
id: tk-d3cabe
type: improvement
status: open
priority: medium
title: Extend byte_fill codegen optimization in al-codegen-c to cover short constant-range loops (<= 4096)
created_at: 2026-12-06T18:18:28Z
updated_at: 2026-12-06T18:18:28Z
created_by: agent
tags: codegen, performance
depends_on:
---

In compiler/crates/al-codegen-c/src/lower.rs (around lines 581-594), the byte_fill optimization that lowers `for _ in a..b { bytes_push(inout buf, byte); }` to `al_bytes_fill_chunk` is gated on `!short`, where `short` is `b - a <= 4096`.

As a result, common fixed-size buffer initializations such as 0..4096 (used in examples/word-count) fall back to 4,096 per-byte push calls instead of bulk memset fill.

Acceptance criteria:
- Apply al_bytes_fill_chunk cleanly to constant-range byte fills above a small threshold (e.g. >= 16 bytes) while preserving exact trap behavior (AL_TRAP_OOM) and safepoint bounds (<= 4096 per chunk).
- Add a codegen unit test in compiler/crates/al-codegen-c/ verifying 0..4096 emits al_bytes_fill_chunk and passes make test-compiler and make asan.

## Log
- 2026-12-06T18:18:28Z [agent] created
