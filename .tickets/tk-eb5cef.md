---
id: tk-eb5cef
type: bug
status: done
priority: medium
title: Accept bounded LEA stack-pointer frame allocations in native qualification
created_at: 2026-12-08T07:39:13Z
updated_at: 2026-12-08T08:57:15Z
created_by: swarm/omp
model: openai-codex/gpt-6.1-terra
tags: native-qualification, compiler
depends_on:
---

## Problem
`runtime/qualification/check.py` checks the computed address of every LEA against the current red zone before interpreting stack-pointer updates. A valid x86-64 prologue such as `push %rbp; mov %rsp,%rbp; lea -0x90(%rsp),%rsp` therefore fails as an access 144 bytes below the stack pointer, although LEA allocates a frame and dereferences nothing. An ASan/UBSan host compiled with this prologue was refused `E_TARGET_UNSUPPORTED` despite the bounded stack allocation.

## Acceptance
Model a provable LEA to `%rsp` as a stack-pointer update with its correct depth. Continue to reject unprovable stack-pointer updates and LEAs into other registers that compute addresses below the red zone; do not weaken actual memory-access checks. Add deterministic checker cases for both the accepted allocation and rejected cases.

## Verification
`cd runtime/qualification && python3 -m unittest -q test_check.InterpretationTest`

## Log
- 2026-12-08T07:39:13Z [swarm/omp] created
- 2026-12-08T08:52:42Z [swarm/omp] claimed (ttl=30m)
- 2026-12-08T08:53:42Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T08:54:42Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T08:55:42Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T08:56:42Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T08:57:15Z [swarm/omp] done: Implemented in 600f3aa309c588002a0451e02fabf4965a039ccf and integrated to main. Passed python3 -m unittest -q test_check.InterpretationTest and test_check.HostProfileTest.
