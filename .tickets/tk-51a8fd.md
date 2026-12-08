---
id: tk-51a8fd
type: task
status: done
priority: high
title: Time a vectorization-friendly row-major GEMM with strict FP against C
created_at: 2026-12-08T14:31:05Z
updated_at: 2026-12-08T14:52:05Z
created_by: omp-perf-planning
model: openai-codex/gpt-6.2-astra
tags: performance, c-parity, fast-bench, benchmark
depends_on: tk-c08607
---

Ship a selectable Zorn versus C17 developer benchmark under the existing focus command, not another all-language run. Background: bench/cross-language/numeric/{workload.zorn,native.c,bench.py,oracle.py,README.md}; unlike bench/programs/matrix.zorn this is the i,k,j algorithm.

## Owned Files
bench/steady/cases/gemm-ikj.py; its own focused oracle/adapter tests (e.g. bench/steady/cases/test_gemm_ikj.py). Reuse the existing sources below without changing the full-suite defaults. No changes to the common runner or other families' cases.

## Work and correctness
Use the supported 64×64 case and exactly the same i,k,j loop order, layout, initialization and strict -ffp-contract=off on both sides. No BLAS, transposition, fast-math, FMA, or changing the C baseline to make Zorn look better. Setup and output validation stay outside kernel time; reset the accumulator equally.
Independent acceptance: the existing exact integer dot-product oracle must agree for every output element; corrupt one element in a validation test. Record ns/product and the compiler used. This is the short reproducer for the historical C vectorization vs Zorn gap, not a claim about all matrix programs.

## Acceptance and verification
- Build/run only the selected real verified Zorn workload and an idiomatic hand-written C17 reference with the same backend, shipped -O2/FP settings, fixture/seed, algorithm, workload units and timed boundary. No alternate language called C, unchecked Zorn, fake work, stub, or changes to the production tests to get a better ratio. Report any meaningful representation differences. Use the common case protocol from tk-c08607.
- Return the raw alternating pinned pairs, ns per stated unit, median T(Zorn)/T(C), range, checksum and whole-command wall time. Compare a saved JSON with `--baseline`; refuse a different workload/fixture/settings or wrong result. Aim for 3–10 s warm; the entire successful command must take strictly <60 s including startup, incremental builds and validation (outer 55 s deadline; preparation of the image/toolchain separately and explicitly). Do not cut correctness checks to meet the deadline. Batch tiny kernels enough to exceed timer noise on both sides; do not time the independent oracle.
- Pick CPU from the allowed affinity mask, for example `CPU=$(python3 -c 'import os; print(min(os.sched_getaffinity(0)))')`. Run from the repository root in the shared benchmark image. Verify from the shell:
  time timeout -k 2s 55s bench/docker/run.sh focus --cpu "$CPU" -- gemm-ikj
  Save a baseline in an --io-dir mount and repeat with `--baseline /io-work/base.json`; run the case-specific positive and negative oracle tests. Record actual end-to-end times and ratios in the ticket. `hold` is valid; advance to a neighboring kernel or real app only on the common >=10% absolute and normalized win with stable C and separated ranges. No full matrix or performance qualification. No production optimization required to deliver this measurement.

## Log
- 2026-12-08T14:31:05Z [omp-perf-planning] created
- 2026-12-08T14:48:25Z [swarm/claude] claimed (ttl=30m)
- 2026-12-08T14:49:25Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T14:50:25Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T14:51:25Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-08T14:52:05Z [swarm/claude] note: Measured CPU 15 (load ~1.3-2.1), cc = gcc 16.2.1, image zorn-bench:9dd34c74. Warm end to end (external time): 7.14 s; Zorn 1.965 vs C 0.373 ns/product, T(Zorn)/T(C) median 5.27, range [5.18, 5.70]; checksum sha256:e34c590e...; timed kernel 0.18 s, case build 2.4 s, timed phase 4.2 s. --baseline repeat: 7.24 s, ratio 5.20 [5.08, 6.16], hold (checked 0.987x, C 1.016x). Baselines with changed setup or result: refused, exit 1. Unit: one sample = 48 fresh processes x one 64^3 GEMM (each ~98 us C, ~380 us Zorn, far above timer noise); each starts from a zeroed C, so the accumulator reset is equal by construction. Representation: Zorn Seq<f64> state fields, checked indexing + safepoints, -fPIC shared cell, -fno-strict-aliasing; C restrict arrays in a static executable. Reproduces the historical gap; no production change.
- 2026-12-08T14:52:05Z [swarm/claude] done: Implemented in 4c3bf69 on main. Checks: python3 -B -m unittest discover -s bench/steady/cases -p test_gemm_ikj.py (8 OK: exact oracle passes, one corrupted element at 4 positions fails, wrong length/NaN/missing/mismatched checksum fail, real native.c output passes and its corruption fails); python3 -B -m unittest discover -s bench -p test_report.py (22 OK); timeout -k 2s 55s bench/docker/run.sh focus --cpu 15 -- gemm-ikj (7.14 s), repeat with --baseline (7.24 s, hold), refused changed-setup/result baselines, focus -- --list. No full matrix or qualification run.
