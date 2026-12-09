---
id: tk-e67ce7
type: task
status: cancelled
priority: high
title: Optimize recursive calls and deep call chains in checked code generation
created_at: 2026-12-08T14:31:05Z
updated_at: 2026-12-09T03:34:24Z
created_by: omp-perf-planning
model: openai-codex/gpt-6.2-astra
tags: performance, c-parity, fast-bench, benchmark, production-optimization
depends_on: tk-c08607
---

Improve the shipped language implementation using the selectable Zorn/C17 case as its reproducer. Build the short case first if missing, then freeze it for baseline and candidate. Background: bench/programs/calls.zorn, bench/ref/calls.c, bench/RESULTS.md (tk-766da5). The original combined checked baseline is about 3.8x GCC C; its two call shapes are not separately timed.

## Owned Files
Production scope: compiler/crates/zorn-codegen-c/src/lower.rs and a focused regression under compiler/crates/zorn-codegen-c/tests/. Record which path the profile supports before editing a shared file.
Measurement scope: bench/steady/cases/calls-tree.py, bench/steady/cases/calls-depth.py; its own focused oracle/adapter tests (e.g. bench/steady/cases/test_calls_tree.py). New isolated fixtures bench/programs/calls-{tree,depth}.zorn and bench/ref/calls-{tree,depth}.c if needed. Do not edit the existing combined cells. No changes to the common runner or other families' cases.

## Production experiment
Use the split cases to locate the cost of entry checks and returning calls. Try a generally valid change to entry-check lowering or frame materialization for calls; unlike tk-e963d3 this is not about decrements. Keep a check at every required entry and preserve stack-overflow/interrupt sites. Test shallow and deep paths and use combined calls as the neighbor.

## Work and correctness
Deliver independently selectable calls-tree (fib(25)) and calls-depth (depth(2000)); both use runtime-supplied sizes and the original algorithms. Preserve the combined calls case for absolute comparisons; never substitute a loop, memoized Fibonacci, or a switch on the fixture in either program. One invocation selects just one shape.
Independent acceptance: fib(25)=75025; depth(2000)=2000. Verify zero/one and a second nontrivial size with an iterative oracle outside the timer. Verify result and number of top-level invocations without instrumenting recursive edges on just one side.

## Acceptance and verification
- Build/run only the selected real verified Zorn workload and an idiomatic hand-written C17 reference with the same backend, shipped -O2/FP settings, fixture/seed, algorithm, workload units and timed boundary. No alternate language called C, unchecked Zorn, fake work, stub, or changes to the production tests to get a better ratio. Report any meaningful representation differences. Use the common case protocol from tk-c08607.
- Return the raw alternating pinned pairs, ns per stated unit, median T(Zorn)/T(C), range, checksum and whole-command wall time. Compare a saved JSON with `--baseline`; refuse a different workload/fixture/settings or wrong result. Aim for 3–10 s warm; the entire successful command must take strictly <60 s including startup, incremental builds and validation (outer 55 s deadline; preparation of the image/toolchain separately and explicitly). Do not cut correctness checks to meet the deadline. Batch tiny kernels enough to exceed timer noise on both sides; do not time the independent oracle.
- Pick CPU from the allowed affinity mask, for example `CPU=$(python3 -c 'import os; print(min(os.sched_getaffinity(0)))')`. Run from the repository root in the shared benchmark image. Verify from the shell:
  time timeout -k 2s 55s bench/docker/run.sh focus --cpu "$CPU" -- calls-tree
  time timeout -k 2s 55s bench/docker/run.sh focus --cpu "$CPU" -- calls-depth
  Save a baseline in an --io-dir mount and repeat with `--baseline /io-work/base.json`; run the case-specific positive and negative oracle tests. Record actual end-to-end times and ratios in the ticket. A `hold` is a valid measurement but does not close this optimization ticket. No full matrix or performance qualification.

## Required: optimize the shipped compiler or runtime
Apply AGENTS.md § Comparative benchmarks: the measurement is the starting line, not the deliverable. Build one real, generally applicable candidate in the shipped compiler, code generator, verifier-backed lowering or native target runtime on this case's hot path so ordinary unchanged programs benefit. The same agent who establishes the baseline owns this trial. Do NOT rewrite Zorn source (including benchmarks, examples, apps or Zorn libraries), change the algorithm/representation of the test program or tune the peer. Benchmark-only edits, running the same binary twice, disassembly by itself, adjusting inputs/C, or a recommendation for later do not satisfy this ticket. Keep the workload, C control, oracle, compiler flags, safety checks and timed scope fixed across the comparison.

1. Get an unchanged baseline on the same core/image. Locate a cost in the real execution path and state a falsifiable hypothesis (symbol, cost, expected effect). Implement the production diff in the claimed worktree; preserve the first failing trap, evaluation order, safepoints, checked bounds/overflow, borrow and ABI contracts. No benchmark-specific branch or delegating the Zorn work to C.
2. Exercise the changed behavior and its callers: run a focused correctness/regression test including the relevant edge case, then the short checked Zorn/C case before and after the patch. Record exact base/candidate revisions or recoverable patch, commands, oracle/checksum, absolute Zorn and C times, paired ratio/range, core and whole-command time. Use the existing <60 s command-to-JSON loop (target 3–10 s warm); no long qualification between edits.
3. Keep a safe measured win; `advance` (>=10% absolute and normalized, C within 5%, disjoint paired ranges) warrants the next neighboring case/real app. `hold` rejects the candidate; it is NOT ticket completion. Do not merge a regression. Confirm a win on a different ordinary program exercising the same path. If a credible second mechanism exists after rejection, try it in production code and repeat. If no safe win remains, preserve the rejected diff/results in a recoverable handoff, state what failed and the next decision, and release open for the owner. Do not silently close a gap because it was measured or because the first idea failed. Normal `done` needs an integrated production change with passing correctness tests and reproducible benefit; a negative-only close requires the owner's explicit decision. Never manufacture a win on a case already at parity.

## Log
- 2026-12-08T14:31:05Z [omp-perf-planning] created
- 2026-12-08T15:02:59Z [omp-perf-planning] updated
- 2026-12-08T15:09:27Z [omp-perf-planning] updated
- 2026-12-08T16:33:29Z [swarm/omp] claimed (ttl=30m)
- 2026-12-08T16:34:29Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T16:35:29Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T16:36:29Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T16:37:29Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T16:38:29Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T16:39:29Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T16:40:29Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T16:41:01Z [swarm/omp] note: Baseline before code-generator changes at 598d62bbf0ab347445f175317ecd81fe808309b7, shared benchmark image, CPU 0: calls-tree 214947 ns/call Zorn vs 57530.5 ns C, paired median 3.7252 (range 3.6819–3.7851), checksum fib(25)=75025, 2.943 s shell wall. calls-depth 4130.15 ns/call vs 1.38002 ns C, paired median 3023.17 (range 2711.57–4547.97), depth(2000)=2000, 8.577 s shell wall. Both used six alternating pairs; exact JSON and generated baseline artifacts are in the worktree session benchmark directory. Size 0, size 1 and size 13/73 were checked independently on both sides. Disassembly: checked fib has two recursive calls and stack/poll entry checks; C fib is aggressively optimized. Checked depth has one recursive call, an entry stack/poll check and an overflow-checked return, while GCC reduces the C depth reference to its argument. Thus the representation difference is native recursion under observable checks vs optimized C, not a pure call/entry-check ratio. The preexisting focus comparator incorre
- 2026-12-08T16:41:29Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T16:42:27Z [swarm/omp] note: Production trial hypothesis: GCC saves registers in checked fib before its common leaf return, visible in the baseline disassembly. Mark a general return-only guard as likely in C lowering so GCC can favor its short path and potentially shrink-wrap recursive-call frame materialization, without moving or omitting any entry stack check, poll, expression, call or trap. Expect faster shallow branching calls; the deep chain is a necessary counterexample because its base case is rare. Reject the hint if it does not improve the checked case without a neighbor regression.
- 2026-12-08T16:42:29Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T16:43:29Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-09T02:04:05Z [swarm/omp] reclaimed: previous claim by swarm/omp expired (lease_expired)
- 2026-12-09T02:04:05Z [swarm/omp] claimed (ttl=45m)
- 2026-12-09T02:10:33Z [swarm/omp] note: Handoff experiment da34b593546df12951e8a5cc6caba23c15c5cecc on agent/tk-e67ce7-omp, based on 598d62bbf0ab347445f175317ecd81fe808309b7. DO NOT MERGE: the return-only-guard likelihood hint is a rejected production trial, not an accepted optimization. Split cases and regression tests remain available on that branch.
- 2026-12-09T02:10:33Z [swarm/omp] note: The shared image, CPU 0, shipped -O2/FP flags and six alternating pairs were used for all reported runs. Tree: 40 invocations/sample, fib(25)=75025. Depth: 200000 invocations/sample, depth(2000)=2000. Both sides independently passed sizes 0, 1 and 13/73 and the encoded invocation count.
- 2026-12-09T02:10:33Z [swarm/omp] note: tree base raw alternating [Zorn,C] ns per invocation: [[209066.725,57883.25],[214755.625,58346.85],[217064.975,57714.125],[217010.6,56394.075],[215229.1,58202.45],[218780.25,59105.45]]
- 2026-12-09T02:10:33Z [swarm/omp] note: tree base summary {"summary":{"checked_ns":216119.85,"c_ns":58042.85,"ratio_vs_c":3.699731486400341,"ratio_range":[3.6118691504018865,3.8481099299882127]},"result":12884976913,"result_final":206158505233,"command_wall_s":2.860}; shell wall 2.877s.
- 2026-12-09T02:10:33Z [swarm/omp] note: tree candidate raw alternating [Zorn,C] ns per invocation: [[220169.65,59921.925],[218993.075,59732.95],[223241.675,59857.325],[226232.2,60702.9],[228825.75,61711.75],[224749.675,60813.775]]
- 2026-12-09T02:10:33Z [swarm/omp] note: tree candidate summary {"summary":{"checked_ns":223995.675,"c_ns":60312.412500000006,"ratio_vs_c":3.7018402027175377,"ratio_range":[3.6662022384630264,3.729563173763612]},"result":12884976913,"result_final":206158505233,"command_wall_s":2.908}; shell wall 2.928s.
- 2026-12-09T02:10:33Z [swarm/omp] note: depth base raw alternating [Zorn,C] ns per invocation: [[2961.363525,1.09462],[3055.87167,1.094675],[3062.436315,1.11837],[3058.75589,1.098845],[3067.780735,1.094775],[3083.954775,1.09596]]
- 2026-12-09T02:10:33Z [swarm/omp] note: depth base summary {"summary":{"checked_ns":3060.5961024999997,"c_ns":1.0953675,"ratio_vs_c":2787.5944487877696,"ratio_range":[2705.380428824615,2813.9300476294757]},"result":12884903888,"result_final":859027818940368,"command_wall_s":6.396}; shell wall 6.414s.
- 2026-12-09T02:10:33Z [swarm/omp] note: depth candidate raw alternating [Zorn,C] ns per invocation: [[3256.872315,1.17128],[3436.74408,1.171055],[3506.61194,1.40747],[3493.04388,1.199765],[3433.35729,1.199465],[3408.984925,1.19889]]
- 2026-12-09T02:10:33Z [swarm/omp] note: depth candidate summary {"summary":{"checked_ns":3435.050685,"c_ns":1.1991775,"ratio_vs_c":2852.9290972657436,"ratio_range":[2491.429259593455,2934.7418182749743]},"result":12884903888,"result_final":859027818940368,"command_wall_s":6.991}; shell wall 7.012s.
- 2026-12-09T02:10:34Z [swarm/omp] note: combined base raw alternating [Zorn,C] ns per invocation: [[240366.775,62563.55],[242694.75,63668.125],[243122.725,63946.225],[244759.725,63834.7],[243214.85,64080.025],[242476.65,64217.075]]
- 2026-12-09T02:10:34Z [swarm/omp] note: combined base summary {"summary":{"checked_ns":242908.7375,"c_ns":63890.462499999994,"ratio_vs_c":3.806929624335628,"ratio_range":[3.775890602304761,3.841961893147048]},"result":77025,"result_final":77025,"command_wall_s":5.274}; shell wall 5.299s.
- 2026-12-09T02:10:34Z [swarm/omp] note: combined candidate raw alternating [Zorn,C] ns per invocation: [[217734.55,57754.05],[218593.075,58525.475],[219966.925,59159.6],[222570.675,60140.025],[222764.275,60634.075],[222869.7,61845.975]]
- 2026-12-09T02:10:34Z [swarm/omp] note: combined candidate summary {"summary":{"checked_ns":221268.8,"c_ns":59649.8125,"ratio_vs_c":3.7095346341132838,"ratio_range":[3.6036249731692322,3.7700308463215997]},"result":77025,"result_final":77025,"command_wall_s":2.839}; shell wall 2.858s.
- 2026-12-09T02:10:34Z [swarm/omp] note: Tree candidate/base: checked 1.0364x, C 1.0391x, paired ratio 1.00057x; ratio ranges overlap, so HOLD. Depth was noisier: C moved 9.48%; no reproducible win. The return hint cannot be integrated on this evidence. Combined calls neighbor checksum 77025 is recorded above.
- 2026-12-09T02:10:34Z [swarm/omp] note: Correctness after the last edit: container cargo test -p zorn-codegen-c --test call_branch --test safepoint_coalesce passed 7 tests on available GCC/Clang, including recursive stack-overflow and deadline trap sites; python3 -B -m unittest discover -s bench/steady/cases -p test_calls_tree.py passed 2 tests. Both split cases passed runtime oracle edges.
- 2026-12-09T02:10:34Z [swarm/omp] note: Baseline self-comparison succeeded; a real candidate --baseline comparison failed because the only setup change was the generated bundle hash (confirmed bug tk-198d5c). Next: discard the rejected hint, fix or work around that comparator separately, and identify a new measured mechanism preserving every entry poll, stack site and overflow trap.
- 2026-12-09T02:10:45Z [swarm/omp] note: tree final candidate raw alternating [Zorn,C] ns per invocation: [[239858.5,65236.7],[240623.7,65893.5],[243692.9,65825.6],[247504.225,65533.225],[245668.9,69313.425],[247368.55,66308.775]]
- 2026-12-09T02:10:45Z [swarm/omp] note: tree final candidate summary: {"summary":{"checked_ns":244680.9,"c_ns":65859.55,"ratio_vs_c":3.689420477974489,"ratio_range":[3.5443191560653653,3.7767746818503136]},"result":12884976913,"result_final":206158505233,"command_wall_s":3.157}; noisy C medians invalidate an advance decision.
- 2026-12-09T02:10:45Z [swarm/omp] note: depth final candidate raw alternating [Zorn,C] ns per invocation: [[3515.746365,1.2902],[3695.52291,1.260635],[3749.175565,1.291115],[3701.760175,1.32835],[3651.58159,1.25883],[3636.964005,1.258835]]
- 2026-12-09T02:10:45Z [swarm/omp] note: depth final candidate summary: {"summary":{"checked_ns":3673.5522499999997,"c_ns":1.2754175,"ratio_vs_c":2894.9624449872363,"ratio_range":[2724.962304293908,2931.477318970202]},"result":12884903888,"result_final":859027818940368,"command_wall_s":7.471}; noisy C medians invalidate an advance decision.
- 2026-12-09T02:10:57Z [swarm/omp] release: HOLD: no reproducible improvement. Trial da34b59354 is pushed on agent/tk-e67ce7-omp for handoff, not merge. See recorded pairs, tests, and comparator bug tk-198d5c; discard the return-guard hint before the next experiment.
- 2026-12-09T03:34:24Z [claude/gemm-opus] cancel: Cancelled by owner decision 2026-12-09: comparative benchmarks (Zorn against C and other languages) are worked one case at a time. The only open comparative ticket is the focus tk-901423 (gemm-ikj at n=64). This ticket is listed in the queue in DESIGN.md §10.9; reopen it from there once the focus is done. The reproducer and the acceptance loop in this record stay valid.
