---
id: tk-3dee1c
type: improvement
status: done
priority: high
title: Strip-mine bounded non-unit-stride while loops and diagnose Clang codegen regressions on Mandelbrot and Sieve
created_at: 2026-12-06T18:18:28Z
updated_at: 2026-12-07T04:24:48Z
created_by: agent
tags: codegen, performance
depends_on:
---

Disassembly and cross-compiler measurements in bench/cross-language/ revealed two concrete codegen gaps:
1. In sieve.al, the inner marking loop `while k <= 5000 { flags[cast<usize>(k - 1)] = false; k = k + i; }` executes a safepoint poll, checked addition, and bounds check on every iteration, contributing to the 1.46x gap vs matched C++ (GCC) and 1.70x (Clang). Recognize bounded monotone step loops so they can strip-mine safepoints within the DESIGN.md §7.4 <= 4096-iteration guarantee.
2. agentlang compiled with Clang 23 is ~20% slower than GCC 16 on mandelbrot.al (2,065 us vs 1,728 us) and ~16% slower on sieve.al (7.75 us vs 6.68 us), while being ~7% faster on queens.al. Inspect generated C and LLVM IR to identify which helper macros or branch hints hurt Clang codegen.

Acceptance criteria:
- Keep all overflow, bounds, and safepoint traps strictly active and verified by conformance tests.
- Report GCC and Clang before/after timings and disassembly on sieve.al, mandelbrot.al, and bench/steady.

## Log
- 2026-12-06T18:18:28Z [agent] created
- 2026-12-07T03:27:46Z [herdr-tk-3dee1c] claimed (ttl=1h)
- 2026-12-07T03:29:09Z [herdr-tk-3dee1c] note: DESIGN.md section 7.4 currently requires a poll on every while back-edge, while this ticket requests strip-mining bounded monotone while loops. Question: should a proven bounded monotone while be treated as a counted loop for safepoints? I will use that reading, consistent with the <=4096-iteration bound and the design principles, and amend section 7.4 and its revision log with the precise admitted case; all other while loops retain back-edge polling.
- 2026-12-07T03:42:30Z [herdr-tk-3dee1c] note: Baseline preserved at the assigned branch base; GCC conformance at O0/O2 and the initial direct poll probe passed. A first independent-counter lowering regressed Sieve, so the current uncommitted candidate uses a bounded induction-value chunk for ascending loops, with per-iteration fallback for non-positive strides; descending loops use an iteration counter. Full corpus and matched Docker measurements are in progress.
- 2026-12-07T03:46:36Z [herdr-tk-3dee1c] heartbeat (ttl=1h)
- 2026-12-07T04:02:02Z [herdr-tk-3dee1c] note: The conservative loop lowering, trap/edge conformance cases, direct 4096-iteration poll probes and benchmark study are in the assigned worktree. make test-compiler passes including LeakSanitizer outside the sandbox; GCC and Clang O0/O2 plus sanitized conformance pass. The shared Docker suite had one report-test error during concurrent load; its isolated rerun passed. Full suite and end-to-end gates remain in progress. Main has advanced to 21b610a and will be merged and retested after the tested commit.
- 2026-12-07T04:03:01Z [herdr-tk-3dee1c] note: Committed and pushed topic commit 23c91a6ae75aed74de7dc241565600e16ac166a2 to both remotes. make test-compiler and all conformance profiles passed. The full Docker suite ran 86 tests with one error because the machine-settings guard observed a change; the isolated report test passed on rerun. Full project gate is still running; merge main and rerun the affected suites before completion.
- 2026-12-07T04:04:54Z [herdr-tk-3dee1c] note: make test passed on 23c91a6 (all nine end-to-end suites passed, zero skipped). Merged concurrent main 21b610a cleanly as 7b596ffc0b1bbb05f440e3e1b1f92639d8f20bd0 and pushed the topic branch to both remotes; rerunning compiler and Docker checks on the combined revision before integration.
- 2026-12-07T04:10:28Z [herdr-tk-3dee1c] note: Concurrent main 7cb621f adds a graph benchmark and documentation only; merged it cleanly as 4657f4a3b93a75d52c260a85bd855e61f5105edc and pushed the topic branch to both remotes. The full Docker suite and sanitizer gate started on 7b596ff with unchanged compiler and pre-existing tests; running the added graph adapter tests separately on the new merge.
- 2026-12-07T04:15:05Z [herdr-tk-3dee1c] note: make asan passed, including all nine end-to-end suites with zero skips, and merged compiler tests passed. Main b88850e added compiler-scaling benchmarks and already-committed ticket records; merged it cleanly as b4f84ae68d2375bfe07c24268d512abfee7629e8 without staging local ticket files, then pushed both topic remotes. Running its new scaling adapter tests; the existing Docker suite continues.
- 2026-12-07T04:20:54Z [herdr-tk-3dee1c] note: The pinned 27-round Sieve/Mandelbrot comparison across 27 implementations passed. An audit found that the earlier study driver interleaved but did not balance every position, so I am correcting and testing its rotation and rerunning the paired and helper measurements before the final report; no compiler behavior changed.
- 2026-12-07T04:20:59Z [herdr-tk-3dee1c] heartbeat (ttl=1h)
- 2026-12-07T04:24:42Z [herdr-tk-3dee1c] note: Integrated commit 599e018b9486115fc400b2a2f24f14b0b7bdb5af: both configured main branches verified at that commit. Checks: make test on 23c91a6 (nine E2E suites, zero skips); make test-compiler and make asan on 7b596ff (same compiler/runtime sources through integration); bench/docker/run.sh test on 7b596ff (91 tests, zero skips); graph, compiler-scaling and codegen-study rotation adapter tests on later merges (6, 3 and 2 tests, zero skips). Workload commands: bench/docker/run.sh --cpu 6 --io-dir <results-dir> -- python3 -IB bench/cross-language/codegen-study/compare.py; and bench/docker/run.sh --cpu 6 -- python3 -IB bench/cross-language/run.py /opt/awfy --cpu 6 --workload sieve --workload mandelbrot --rounds 27 --java-warmup 10 --java-samples 2 --script-warmup 10 --script-samples 2. The balanced samples and GCC/Clang disassembly analysis are in bench/cross-language/codegen-study/README.md and measurement.json.
- 2026-12-07T04:24:48Z [herdr-tk-3dee1c] done: Integrated as 599e018b9486115fc400b2a2f24f14b0b7bdb5af on both main remotes; make test, make test-compiler, make asan, Docker adapter suites and balanced cross-language workloads passed as detailed in the preceding note.
