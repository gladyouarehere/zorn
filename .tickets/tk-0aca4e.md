---
id: tk-0aca4e
type: task
status: open
priority: medium
title: Time actual LZ4 block compression and decompression against C
created_at: 2026-12-08T14:32:20Z
updated_at: 2026-12-08T14:32:20Z
created_by: omp-perf-planning
model: openai-codex/gpt-6.2-astra
tags: performance, c-parity, fast-bench, benchmark
depends_on: tk-c08607
---

Ship a selectable Zorn versus C17 developer benchmark under the existing focus command, not another all-language run. Background: bench/cross-language/bytes/{workload.zorn,native.c,byte_smoke.py,README.md}.

## Owned Files
bench/steady/cases/lz4.py; its own focused oracle/adapter tests (e.g. bench/steady/cases/test_lz4.py). Reuse the existing sources below without changing the full-suite defaults. No changes to the common runner or other families' cases.

## Work and correctness
Use 32 KiB of the existing mixed run/random fixture in a matched raw-block encode+decode. Charge equivalent output allocation/capacity policies and report ns/input byte and compressed size. Reuse the existing greedy match rules; never substitute memcpy or an external native codec on the Zorn side.
Independent acceptance: independently decode what each encoder actually emitted and verify all reconstructed bytes against the original. Check short literal-only input and a repeat longer than one literal run; corrupted output must fail. A matching length or a private round-trip alone is not enough.

## Acceptance and verification
- Build/run only the selected real verified Zorn workload and an idiomatic hand-written C17 reference with the same backend, shipped -O2/FP settings, fixture/seed, algorithm, workload units and timed boundary. No alternate language called C, unchecked Zorn, fake work, stub, or changes to the production tests to get a better ratio. Report any meaningful representation differences. Use the common case protocol from tk-c08607.
- Return the raw alternating pinned pairs, ns per stated unit, median T(Zorn)/T(C), range, checksum and whole-command wall time. Compare a saved JSON with `--baseline`; refuse a different workload/fixture/settings or wrong result. Aim for 3–10 s warm; the entire successful command must take strictly <60 s including startup, incremental builds and validation (outer 55 s deadline; preparation of the image/toolchain separately and explicitly). Do not cut correctness checks to meet the deadline. Batch tiny kernels enough to exceed timer noise on both sides; do not time the independent oracle.
- Pick CPU from the allowed affinity mask, for example `CPU=$(python3 -c 'import os; print(min(os.sched_getaffinity(0)))')`. Run from the repository root in the shared benchmark image. Verify from the shell:
  time timeout -k 2s 55s bench/docker/run.sh focus --cpu "$CPU" -- lz4
  Save a baseline in an --io-dir mount and repeat with `--baseline /io-work/base.json`; run the case-specific positive and negative oracle tests. Record actual end-to-end times and ratios in the ticket. `hold` is valid; advance to a neighboring kernel or real app only on the common >=10% absolute and normalized win with stable C and separated ranges. No full matrix or performance qualification. No production optimization required to deliver this measurement.

## Log
- 2026-12-08T14:32:20Z [omp-perf-planning] created
