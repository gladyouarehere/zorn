---
id: tk-d3cabe
type: improvement
status: done
priority: medium
title: Extend byte_fill codegen optimization in al-codegen-c to cover short constant-range loops (<= 4096)
created_at: 2026-12-06T18:18:28Z
updated_at: 2026-12-07T07:13:26Z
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
- 2026-12-07T06:53:31Z [swarm/codex] claimed (ttl=30m)
- 2026-12-07T06:54:31Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T06:55:31Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T06:56:31Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T06:57:31Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T06:58:31Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T06:59:31Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T07:00:31Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T07:01:31Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T07:02:31Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T07:03:31Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T07:04:31Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T07:05:31Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T07:06:31Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T07:07:31Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T07:08:31Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T07:09:31Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T07:10:31Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T07:11:31Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T07:12:31Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T07:13:25Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T07:13:26Z [agent] done: 7362a53b4fe0 Extended byte-fill lowering to optimize constant integer ranges of 16 through 4096 iterations with one pre-fill safepoint, while retaining bounded chunking for longer usize ranges. Added GCC/Clang, allocation-failure, safepoint, and ASan/UBSan regression coverage. Verified make test-compiler, make asan (9 end-to-end suites passed, zero skipped), and the targeted byte_fill tests.
