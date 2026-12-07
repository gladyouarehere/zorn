# Incremental verification and build contract

Run from the repository root with Python 3.10 or later.

```sh
python3 tests/projects/incremental-proof/oracle.py
```

[DESIGN.md §5.6](../../../DESIGN.md#reusing-checks-on-the-merged-program-a90)
defines the reuse contract. The oracle runs each vector with an empty,
disabled cache and with previously verified entries. It compares model IR and
canonical source bytes, the manifest and base lineage, structured diagnostics
and fixes, and the simulated host outcome. Expected misses and outcomes are
pinned independently in [vectors.json](vectors.json).

The local edit changes a rule's runtime value and rechecks its body. Its
callers retain proofs that read only the unchanged signature. The fan-out
vector changes that signature and forces 33 inherited callers to be checked,
including 32 unused callers. Separate vectors move a warning and its fix,
reject an inherited field use, add a recursive edge, reconcile a stale
same-IR base, change back to the original IR with a new parent, and produce
different repairs with identical program identity. They also exercise
different native profiles, a denied capability change, invariant rejection
before probation, and rollback during probation.

The model uses canonical JSON over a small fixture vocabulary. It stands in
for the verifier, generated fragments, linked-object qualification and host
and does not implement any of them. Filesystem publication, real diagnostic
fidelity, native behavior and production performance require the real
cold/warm qualification in the design.

## Cold phase measurements

The prerequisite `tk-2d7f98` recorded five measured rounds after one warm-up
on logical CPU 12 in the benchmark container, using GCC 16.2.1
(20260810). The CLI SHA-256 was
`c65243bc5b71c107b8f3ac5e641ceec96e198738de5ac7c7d8d63f739e4f0359`.
The measurement code was integrated at `59b95a5`. The table summarizes the
50,000-line case with 32 modules, two specialization instances and 4,143 work functions.

| Stage | Median (ms) | p95 (ms) |
|---|---:|---:|
| Parse and compose from member bytes | 85.60 | 92.66 |
| IR lowering and initial layout | 84.28 | 88.71 |
| Check lowered program | 103.12 | 114.46 |
| IR finalization | 584.69 | 634.06 |
| Whole-program C generation, including recheck | 3,190.53 | 3,572.81 |
| Merge and verify the one-function patch | 1,904.86 | 2,011.24 |
| Patch C generation | 6,419.67 | 6,886.39 |
| C backend, excluding qualification | 9,549.49 | 10,823.81 |
| Complete patch verify, generate, build and qualify | 17,794.84 | 24,060.59 |
| Fresh CLI project build | 14,126.22 | 15,967.48 |

Stages time different prepared inputs and overlap with the whole-operation
rows. The patch measurements start with parsed patch and base IR already
available. They exclude transport, installation and probation. The complete
patch interval grew from 282.50 ms at 500 lines to 3,639.72 ms at 10,000
lines and peaked at 1,002,312 KiB RSS in the 50,000-line case. With five
samples the reported p95 is the slowest sample. [Benchmark method and
reproduction command](../../../bench/COMPILER-SCALING.md).

The benchmark edit has two immediate callers (`m0::run` and `m1::run`)
and one additional transitive caller (`workload.step`), at every tier. The
first step from the initialized 50,000-line program produces
`7436800528835969396` for the base and `14496035163458006612` for the edit
according to the workload's numeric oracle. The benchmark measures the
cost of full work for this small affected set. The 33-caller dependency
vector exercises fan-out invalidation separately from those timings.

The local-edit targets in §5.6 are at most 10% of bodies rechecked and at
most half of the same-revision cold median for both merge/verification and
the complete qualified patch build. Those are acceptance targets for a
future implementation. The recorded timings contain no cached trials.
