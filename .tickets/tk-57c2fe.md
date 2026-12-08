---
id: tk-57c2fe
type: task
status: done
priority: medium
title: Add bytecode VM interpreter and AST evaluator dispatch benchmark across languages
created_at: 2026-12-06T18:19:41Z
updated_at: 2026-12-08T04:15:58Z
created_by: agent
tags: benchmark, vm, codegen, cross-language
depends_on:
---

Benchmark a deterministic stack-based bytecode virtual machine (32 opcodes: arithmetic, calls, branches, locals, array ops) and recursive AST evaluator implemented in Zorn using PayloadEnum match dispatch.

Requirements:
- Directly stresses tagged-enum branch prediction, stack/array indexing, and checked arithmetic compared to C, C++, Rust, Java (HotSpot), Go, Zig, Node.js (V8), LuaJIT, and Python.
- Execute multiple deterministic guest programs (Fibonacci, sieve, sorting) and verify exact VM output registers and instruction counts.

## Container verification
Run `make build-compiler` and `make -C runtime test`. For the affected workload, use an available CPU N:

```sh
bench/docker/run.sh --cpu N -- python3 -IB bench/cross-language/vm/bench.py --cpu N --warmup 1 --samples 1 --rounds 1
```

Build and run Zorn and all comparison languages in that same container. Add missing SDKs and dependencies to `bench/docker/Dockerfile` in this ticket, not to the host.

## Log
- 2026-12-06T18:19:41Z [agent] created
- 2026-12-06T19:45:00Z [agent] updated
- 2026-12-06T19:55:59Z [agent] updated
- 2026-12-06T23:06:39Z [codex] updated
- 2026-12-08T00:51:34Z [claude] updated
- 2026-12-08T03:08:18Z [swarm/codex] claimed (ttl=30m)
- 2026-12-08T03:08:36Z [swarm/codex] heartbeat (ttl=45m)
- 2026-12-08T03:09:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:10:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:11:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:12:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:13:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:13:46Z [swarm/codex] note: Built deterministic Fibonacci, sieve, sorting and all-opcode guest fixtures with algorithm-level expected registers and full memory checks; Python interpreter currently reports instruction counts 31932, 1717, 7319 and 76, and the opcode fixture reaches all 32 operations. Added the Zorn payload-enum VM and recursive expression tree; its container build is in progress. Remaining: native and managed ports, benchmark runner, independent count checks and container verification.
- 2026-12-08T03:14:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:15:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:16:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:17:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:18:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:19:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:20:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:21:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:22:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:23:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:24:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:25:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:25:58Z [swarm/codex] note: Implemented ten language ports and the guarded Zorn host, along with a runner that checks every register, full memory, instruction count and AST result for each warmup and sample. C, C++, Rust, Go, Zig, Node.js, LuaJIT and Python agree on all four fixtures in preliminary local runs. The Zorn cell builds in the shared image; container-wide execution and the zero-skip suite are running. No benchmark or test completion is claimed yet.
- 2026-12-08T03:26:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:27:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:28:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:29:11Z [swarm/codex] updated
- 2026-12-08T03:29:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:30:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:31:07Z [swarm/codex] note: Pushed implementation commit c1cd809 on agent/tk-57c2fe. The four VM-specific container tests passed with zero skips, all ten implementations matched every fixture in a shared-container cross-check, and the C VM passed UBSan. The requested pinned run and broader container test suite are still running; do not mark done until those pass and the commit is integrated.
- 2026-12-08T03:31:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:32:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:33:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:34:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:35:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:36:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:37:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:38:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:39:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:40:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:41:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:42:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:43:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:44:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:45:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:46:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:47:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:48:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:49:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:50:08Z [swarm/codex] note: The CPU-pinned shared-container run passed all four guests in all ten implementations. Fixed an import collision with the startup-size benchmark in e72fcaa; discovery now finds all 178 cross-language tests with no import errors, and a regression exercises both import orders. Re-running the VM container tests and pinned workload on the corrected revision; the broader pre-existing suite is still running.
- 2026-12-08T03:50:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:51:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:52:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:53:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:54:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:54:21Z [swarm/codex] note: On e72fcaa the VM-specific shared-container suite passed all 5 tests with zero skips, including all 10 languages and both discovery import orders. The pinned rerun and the larger cross-language suite remain in progress.
- 2026-12-08T03:55:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:56:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:57:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:58:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T03:59:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T04:00:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T04:01:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T04:02:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T04:03:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T04:03:53Z [swarm/codex] updated
- 2026-12-08T04:04:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T04:05:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T04:06:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T04:06:35Z [swarm/codex] note: Following the owner’s updated targeted-check rule: make build-compiler and make -C runtime test passed. The non-root runtime run skipped foreign-UID RPC; ZORN_TEST_RPC_ONLY=foreign_uid passed separately as root in the shared container. The corrected VM-specific container tests passed all 5 tests with no skips. The final pinned workload is still rebuilding; the earlier full cross-language suite remains running and is not required for this ticket.
- 2026-12-08T04:07:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T04:08:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T04:09:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T04:10:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T04:10:39Z [swarm/codex] note: All targeted checks passed on e72fcaa: make build-compiler, make -C runtime test (foreign-UID RPC separately passed as root in the container), all 5 VM tests, and bench/docker/run.sh --cpu 15 -- python3 -IB bench/cross-language/vm/bench.py --cpu 15 --warmup 1 --samples 1 --rounds 1 across all ten languages and four guests. The earlier full cross-language suite was stopped under the owner’s targeted-check rule after reaching startup/compile-size cases; it had not reported failures and is not recorded as passed. Integrating next.
- 2026-12-08T04:11:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T04:12:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T04:13:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T04:14:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T04:15:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-08T04:15:58Z [swarm/codex] done: Integrated f094a137d9040a6a39cea61d469c79cbea4f1a9f; checks: make build-compiler; make -C runtime test (foreign_uid passed separately as root in the container); bench/docker/run.sh -- env BENCH_CPU=14 python3 -IB -m unittest discover -s bench/cross-language -p test_vm.py -v (5 passed); bench/docker/run.sh --cpu 15 -- python3 -IB bench/cross-language/vm/bench.py --cpu 15 --warmup 1 --samples 1 --rounds 1 (10 implementations, 4 guests).
