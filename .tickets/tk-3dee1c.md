---
id: tk-3dee1c
type: improvement
status: open
priority: high
title: Strip-mine bounded non-unit-stride while loops and diagnose Clang codegen regressions on Mandelbrot and Sieve
created_at: 2026-12-06T18:18:28Z
updated_at: 2026-12-06T18:18:28Z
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
