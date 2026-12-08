---
id: tk-7f4ee3
type: improvement
status: done
priority: medium
title: Add differential compiler verification comparing GCC vs Clang generated cells across the full conformance corpus
created_at: 2026-12-06T18:19:41Z
updated_at: 2026-12-08T04:20:42Z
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
- 2026-12-08T03:22:13Z [swarm/codex] claimed (ttl=30m)
- 2026-12-08T03:23:13Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:24:13Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:24:31Z [swarm/codex] note: DESIGN.md sections 7.4 and 7.5 leave deadline delivery at the next reached safepoint and retain writes made before that point; the deadline fixtures update counters or recurse while the watchdog runs. Comparing two wall-clock deadline runs byte-for-byte would therefore reject permitted scheduling differences. I will compare the full reflected state and trap site for these fixtures by injecting the same deadline at a fixed safepoint in the test harness; the existing conformance tests continue to exercise the real watchdog. All other cases retain their ordinary execution.
- 2026-12-08T03:25:13Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:26:13Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:27:13Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:28:13Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:29:13Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:30:13Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:31:13Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:32:15Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:33:15Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:34:00Z [swarm/codex] note: Implemented differential corpus runner and real-host scenarios on branch codex/tk-7f4ee3. An initial run compared all 120 fixtures successfully with GCC and Clang at -O2 and with ASan/UBSan; since then the harness gained separate binary stdout/report capture and the full target is being rerun. Optimized real-host observations matched; sanitizer-host and make test are in progress. Changes are uncommitted.
- 2026-12-08T03:34:15Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:35:15Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:36:15Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:37:15Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:38:15Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:39:15Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:40:10Z [swarm/codex] note: DIFF_CC_JOBS=6 make test-diff-cc passed: all 120 runnable fixtures matched with GCC and Clang at -O2 and ASan/UBSan, the output-before-trap check passed, and optimized and sanitizer-host end-to-end workloads matched. make test initially failed a managed-grants build because a concurrent make asan Cargo rebuild briefly removed the worker binary; rerun the normal suite after make asan finishes.
- 2026-12-08T03:40:15Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:41:15Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:42:15Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:43:15Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:44:15Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:45:15Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:46:15Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:47:15Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:48:05Z [swarm/codex] note: Added and passed differential patch checks for code-only replacement, schema migration, probation rollback, trapping migration and trapping byte-buffer migration; both generations are compiled with each compiler, including ASan/UBSan. make -C runtime check-compilers passed. make fuzz-smoke passed; the patch fuzzer reproduced already-known tk-25ce0f and reported no new findings. make asan is still running; rerun make test after it finishes.
- 2026-12-08T03:48:15Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:49:15Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:50:15Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:51:15Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:52:15Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:53:15Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:54:15Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:55:15Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:55:30Z [swarm/codex] note: Final test-diff-cc passed in a separate CARGO_TARGET_DIR: 120 fixtures, binary/text output, five complete patch comparisons, and optimized plus ASan/UBSan live-host scenarios. make fuzz-smoke and GCC/Clang runtime tests passed. make asan and an isolated make test are still running; the previously failing managed-grants test passed in the isolated retry.
- 2026-12-08T03:56:15Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:57:15Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:58:15Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:59:15Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T04:00:15Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T04:01:15Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T04:02:15Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T04:02:15Z [swarm/codex] note: Implemented and pushed as d07ea33 on codex/tk-7f4ee3, based on the integrated language-server update. The full differential target and the expanded sanitizer patch cases passed; a final rerun and the broader make test and make asan gates are still running. No integration to main or ticket closure has been done yet.
- 2026-12-08T04:03:15Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T04:04:15Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T04:04:43Z [swarm/codex] note: Integrated d07ea33 into main on both remotes after the differential target, runtime GCC/Clang checks and fuzz smoke passed. The full make test and make asan runs were already in progress and are being allowed to finish before closure.
- 2026-12-08T04:05:15Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T04:06:15Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T04:07:15Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T04:08:15Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T04:09:15Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T04:10:15Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T04:11:15Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T04:12:00Z [swarm/codex] note: The already-running make asan reached an unrelated failure in sound-playback.sh: pactl reported "Failure: Not supported" selecting the private sink before the provider started. The same sanitizer-mode script failed independently, matching existing open tk-46e519; added evidence there. All differential, runtime-compiler and fuzz checks passed. The rest of the full runs are finishing.
- 2026-12-08T04:12:15Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T04:13:15Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T04:14:15Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T04:15:15Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T04:16:15Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T04:17:15Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T04:18:15Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T04:19:15Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T04:20:15Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T04:20:42Z [swarm/codex] done: Implemented and integrated in d07ea33. Checks passed: make test-diff-cc (120 run cases and five patch scenarios with GCC and Clang, plain and ASan/UBSan, plus live-host workloads); make test (10 E2E suites passed, zero failed or skipped; includes test-compiler and runtime test); make -C runtime check-compilers; make fuzz-smoke (no new findings). make asan passed its runtime tests but ended with E2E 9 passed, 1 failed, 0 skipped: the existing private audio-sink readiness race tk-46e519, also reproduced in a standalone sanitizer playback run.
