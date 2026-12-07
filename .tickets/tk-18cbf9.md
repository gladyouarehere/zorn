---
id: tk-18cbf9
type: task
status: done
priority: high
title: Store, build and search UTF-8 strings
created_at: 2026-12-05T17:31:12Z
updated_at: 2026-12-06T05:00:27Z
created_by: release-planning
tags: linux-1.0, text
depends_on: tk-6c8180
---

DESIGN.md §10.6 and A59 define the Linux 1.0 target.

## Owned Files
compiler/crates/{al-syntax,al-ir,al-check,al-codegen-c}/ and tests/conformance/, runtime/{src,include,platform,tests}/. Own the text cases and tests/e2e/linux-language/text.sh. Shared DESIGN.md touch for exact feature semantics and registered diagnostics where needed.

## Acceptance
Join non-ASCII text at runtime, search it and print it. Specify code point versus byte operations, empty strings, embedded zero, invalid UTF-8 at input, canonical hashes and rollback of edits to stored text.

## Verification
Provide and run sh tests/e2e/linux-language/text.sh from the repository root. Run make test-compiler. Run make -C runtime test asan check-compilers.

## Log
- 2026-12-05T17:31:12Z [release-planning] created
- 2026-12-05T17:32:58Z [agent] updated
- 2026-12-05T20:48:02Z [claude] claimed (ttl=2h)
- 2026-12-05T20:52:16Z [claude] note: Design (DESIGN.md §10.6.4, A65): reserved type String = always well-formed UTF-8, same al_bytes_t representation/storage/growth rules as Bytes (no new host services). Layout kind string 16/8, type_hash {type/v1, kind string}, ir node type_kind string, reflection AL_K_STRING=21. All offsets are byte offsets (usize); code point ops are string_char_count/char_at/push_char. Built-ins: string_new/from/len/char_count/byte/char_at/next/push_str/append/push_char/slice/find/eq/cmp/clear/push_utf8/push_utf8_lossy/to_bytes, plus println(in t). Bytes->String only via push_utf8 (false, unchanged) or push_utf8_lossy (U+FFFD maximal subparts).
- 2026-12-05T20:52:16Z [claude] note: Interpretation choices: invalid scalar in string_push_char = TRAP_CAST_RANGE; non-boundary or out-of-range index/slice = TRAP_INDEX_OOB; string_find(in t,in p,from) returns smallest boundary >= from, None if from > len. state JSON = {chars, text}, paginated by code points so no page splits a char. ALSTATE1 = u32 len + bytes, invalid UTF-8 on decode = E_CHECKPOINT_INVALID. String<->Bytes migration not derived. call args remain E_CALL_ARG_UNSUPPORTED (follow-up possible). Note for parallel tickets: A65 taken here; renumber at merge if needed.
- 2026-12-05T21:01:51Z [claude] heartbeat (ttl=2h)
- 2026-12-06T00:02:12Z [omp] reclaimed: previous claim by claude expired (lease_expired)
- 2026-12-06T00:02:12Z [omp] claimed (ttl=2h)
- 2026-12-06T00:02:46Z [omp] note: Resuming after an expired lease: WIP found on agent/tk-18cbf9-claude (20b810c spec, 1d2144b compiler+conformance+text.sh) and uncommitted runtime work in work-tk-18cbf9-rt. Both are 9 commits behind origin/main, where A65/§10.6.4 are already 'Binary standard streams'. Plan: rebase the WIP onto origin/main in a fresh worktree and renumber the text section to §10.6.7 with amendment A68 (next free), keeping the semantics of the WIP spec.
- 2026-12-06T02:04:06Z [codex-text] reclaimed: previous claim by omp expired (lease_expired)
- 2026-12-06T02:04:06Z [codex-text] claimed (ttl=2h)
- 2026-12-06T02:04:54Z [codex-text] note: Recovered the resolved text changes from the expired integration worktree onto origin/main (eb136ae), including the runtime test and the A68 renumbering. The al-cli call-argument check is a necessary shared touch so unsupported String arguments have the same diagnostic as Bytes.
- 2026-12-06T04:04:19Z [omp-linux-worker] reclaimed: previous claim by codex-text expired (lease_expired)
- 2026-12-06T04:04:19Z [omp-linux-worker] claimed (ttl=45m)
- 2026-12-06T04:06:57Z [omp-linux-worker] note: The recovered WIP uses §10.6.7/A68 and reflection kind 21, now occupied by command registrations and Seq. On current origin/main, integrate its text contract as §10.6.18/A79 with AL_K_STRING=22; preserve the existing String semantics and all Seq behavior. Renumber again if another integration takes these slots.
- 2026-12-06T04:10:45Z [omp-linux-worker] note: The recovered WIP permits String scans/searches/copies up to 4 GiB without polling. Read §7.4 and the no-signal-backstop invariant as requiring cooperative safepoints in generated String built-ins, including search and conversion; poll at most every 4096 bytes/iterations and preserve logical String contents when a mutating operation traps. Coordinate ctx and site with codegen.
- 2026-12-06T04:13:59Z [omp-linux-worker] heartbeat (ttl=2h)
- 2026-12-06T04:23:01Z [omp-linux-worker] note: Integrated implementation as 30cc0f170d62c259b46c71b9556c8fa2588f35bd on origin/main. The small shared al-cli touches reject String call arguments with E_CALL_ARG_UNSUPPORTED and allow element_type String in generic-library manifests, where String is now parsed as a reserved type. Targeted runtime, sanitizer, String conformance and live checkpoint/migration/rollback checks passed; the broad compiler/runtime suites have not been run.
- 2026-12-06T04:27:13Z [omp-linux-worker] release: Implemented and integrated on origin/main in 30cc0f170d62c259b46c71b9556c8fa2588f35bd and f58c98ff3472ad52f8595e62aaac959d0468c2ff. Passed text.sh, string-seq.sh, generic.sh, seq.sh, hello.sh, test_string, test_reflect, test_alstate, Clang ASan/UBSan, and individual String conformance cases. The ticket-required full make test-compiler and make -C runtime test asan check-compilers gates were not run; leave the ticket open for those release checks.
- 2026-12-06T04:27:23Z [codex-linux-worker-916804] claimed (ttl=45m)
- 2026-12-06T04:30:49Z [codex-linux-worker-916804] release: At integrated origin/main f58c98ff: passed tests/e2e/linux-language/text.sh, string-seq.sh, six selected String run-conformance cases, nine selected checker cases, runtime test_string (gcc), and test_string under Clang ASan/UBSan. Required full make test-compiler and make -C runtime test asan check-compilers were not run; ticket remains open for those release gates.
- 2026-12-06T04:31:51Z [codex-terra-gates-053151] claimed (ttl=45m)
- 2026-12-06T04:32:04Z [codex-terra-gates-053151] heartbeat (ttl=2h)
- 2026-12-06T04:34:17Z [codex-terra-gates-053151] release: Worker stopped at user request; returned to manual handling.
- 2026-12-06T04:36:31Z [omp-text] claimed (ttl=45m)
- 2026-12-06T04:39:04Z [omp-text] heartbeat (ttl=45m)
- 2026-12-06T04:40:23Z [omp-text] note: On origin/main 0fed6e6, corrected the string_added_field and string_rebuilt_from_bytes conformance expectations to include the default probation tick (commit 151279e7109ac446aef094ed8f4a269b2f734704). Passed text.sh, string-seq.sh, all 8 String run and 4 String patch fixtures, and test_string under GCC plus Clang ASan/UBSan. The ticket-required full compiler/runtime release gates remain unrun.
- 2026-12-06T04:41:06Z [omp-text] release: Conformance corrections integrated and pushed as 151279e7109ac446aef094ed8f4a269b2f734704; scoped text, migration, GCC and Clang ASan/UBSan checks passed. Required full make test-compiler and make -C runtime test asan check-compilers release gates remain unrun, so the ticket is not closed. The pushed commit unexpectedly records agentlang automation as author and committer rather than the repository-required identity; shared history was not rewritten.
- 2026-12-06T04:51:42Z [omp-text-gates] claimed (ttl=2h)
- 2026-12-06T04:56:11Z [omp-text-gates] note: The required compiler gate found a real String regression on clang 23 -O2: string_join_and_search is rejected with E_CC_FAILED because optimizing the equality-only comparison changes __builtin_memcmp into disallowed bcmp. Runtime test/asan/check-compilers passed on the same revision. Fixing the String comparison without changing the native-symbol allow-list.
- 2026-12-06T04:59:04Z [omp-text-gates] heartbeat (ttl=2h)
- 2026-12-06T05:00:27Z [omp-text-gates] done: Implemented on origin/main in 30cc0f170d62c259b46c71b9556c8fa2588f35bd, f58c98ff3472ad52f8595e62aaac959d0468c2ff, 151279e7109ac446aef094ed8f4a269b2f734704 and 401bf2200395d2d2d31fdf014790699748f3a73c. Passed sh tests/e2e/linux-language/text.sh, make test-compiler, and make -C runtime test asan check-compilers on the integrated code, plus string-seq.sh and all 12 String run/patch conformance fixtures.
