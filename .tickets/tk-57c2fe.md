---
id: tk-57c2fe
type: task
status: open
priority: medium
title: Add bytecode VM interpreter and AST evaluator dispatch benchmark across languages
created_at: 2026-12-06T18:19:41Z
updated_at: 2026-12-06T19:55:58Z
created_by: agent
tags: benchmark, vm, codegen, cross-language
depends_on:
---

Benchmark a deterministic stack-based bytecode virtual machine (32 opcodes: arithmetic, calls, branches, locals, array ops) and recursive AST evaluator implemented in agentlang using PayloadEnum match dispatch.

Requirements:
- Directly stresses tagged-enum branch prediction, stack/array indexing, and checked arithmetic compared to C, C++, Rust, Java (HotSpot), Go, Zig, Node.js (V8), LuaJIT, and Python.
- Execute multiple deterministic guest programs (Fibonacci, sieve, sorting) and verify exact VM output registers and instruction counts.

## Log
- 2026-12-06T18:19:41Z [agent] created
- 2026-12-06T19:45:03Z [agent] updated
- 2026-12-06T19:55:58Z [agent] updated
