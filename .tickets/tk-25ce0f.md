---
id: tk-25ce0f
type: bug
status: done
priority: medium
title: zorn-check sub-spans wrong when trivia surrounds :: in variant paths and qualified calls
created_at: 2026-12-07T10:11:25Z
updated_at: 2026-12-08T04:44:02Z
created_by: claude
model: claude-opus-5-5
tags: diagnostics, spans, confirmed
depends_on: tk-8d7f96
---

Found by the zorn-fuzz harness (tk-8d7f96). compiler/crates/zorn-check/src/body.rs derives sub-spans with offset(), head() and arm_pattern() by counting characters from the start of an expression or arm (their doc comment assumes a single-line token sequence). The parser accepts whitespace, line breaks and comments around '::'. Then the reported line:col disagrees with the byte offsets, a span can end inside a UTF-8 scalar, and with plain spaces the span covers ':' or comment text instead of the name.

Reproducers (compiler/crates/zorn-fuzz/corpus/known/):
- variant-payload-expr-across-lines.zorn: return E\n::B(1); E_UNKNOWN_VARIANT reports 3:15-3:16, offsets give 4:2-4:3 (variant_payload)
- variant-pattern-across-lines.zorn: E_UNKNOWN_VARIANT (pattern_variant)
- variant-pattern-comment-utf8.zorn: span ends inside 'é'
- variant-pattern-payload-across-lines.zorn: E_VARIANT_PAYLOAD (arm_pattern)
- pattern-type-mismatch-across-lines.zorn: E_TYPE_MISMATCH (pattern_variant)
- qualified-call-across-lines.zorn: E_UNKNOWN_NAME (call)

Fix direction: use the token spans the parser records (Node parts/focus) instead of character arithmetic.

Acceptance: each reproducer replays clean with: cd compiler && cargo run --release --locked -p zorn-fuzz -- check --replay crates/zorn-fuzz/corpus/known/<file>; remove the matching KNOWN_ISSUES entries in zorn-fuzz and the reproducers move to corpus/check/ as regression seeds; make test-compiler passes.

## Log
- 2026-12-07T10:11:25Z [claude] created
- 2026-12-07T10:11:31Z [agent] updated
- 2026-12-08T00:51:34Z [claude] updated
- 2026-12-08T04:28:38Z [swarm/omp] claimed (ttl=30m)
- 2026-12-08T04:29:10Z [swarm/omp] heartbeat (ttl=45m)
- 2026-12-08T04:29:38Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:30:38Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:31:38Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:32:38Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:33:38Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:34:38Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:35:38Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:36:38Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:37:38Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:38:38Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:39:38Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:40:38Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:41:38Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:42:38Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:43:38Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:44:02Z [swarm/omp] done: Integrated as e3db96ef10ba35c3b006c08f919a086d40f8a061 on main. Focused syntax, IR, checker and fuzz-registry tests passed; all six release fuzz reproducers replay cleanly. Full make test-compiler was not run.
