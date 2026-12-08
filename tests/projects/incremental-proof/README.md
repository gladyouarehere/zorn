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

## Compiler implementation (tk-5575b0)

The verifier side is described here; the [native build](#native-build) has a separate cache and qualification.

- **Unit certificates** (`compiler/crates/zorn-check/src/reuse.rs`). A unit is a function body,
  the main block or one cell invariant. A check that reports nothing at all is certified with
  the unit's expression slots, the inferred types it interned, and its destruction schedule
  keyed by the preorder index of each block and statement. A certificate is reused only when
  it carries this toolchain's identity and the same warning option, both programs have
  identical declarations in the same order (types, cell, imports, externs and every function's
  visibility and signature), and the unit's item is structurally identical, comments included.
  Any unit with a diagnostic, and every unit after a declaration change, is checked again, so
  diagnostics, spans and fixes always come from current inputs. Structure, module, capability,
  hook, migration and whole-program checks run on the complete merged program every time.
- **Finalization** (`compiler/crates/zorn-ir/src/reuse.rs`). An item identical to a base item
  with the same expression slots contributes its exact wire bytes from the base `ir.json`, and
  its body hash when no shared type hash changed. The frame, manifest, source and `ir_hash` are
  computed from the current program.
- **Toolchain identity** (`compiler/crates/zorn-ir/build.rs`): a hash of the syntax, IR and checker
  sources, `Cargo.lock`, `rustc -vV` and the build profile.
- **Standalone cache** (`compiler/crates/zorn-cli/src/reuse_store.rs`). The user's private
  `$XDG_CACHE_HOME/zorn/verified-bases` (`~/.cache/…` by default, `0700`, owner-checked)
  holds one immutable pack per verified program: exact `ir.json`, canonical source, manifest,
  slots and certificates, published by private temporary file and atomic rename. Readers check
  ownership, permissions, file type, format, toolchain, every section digest and that the IR
  bytes hash to the requested live `ir_hash`; anything else is removed or ignored and the work
  is done afresh. `verify`, `patch` and `apply` still read the live `ir_hash` and grants from the
  host every time and use a pack only for exactly that hash; then the IR is neither fetched nor
  decoded. A freshly fetched base is verified once and recorded, and every verified candidate is
  recorded for the next operation. A managed worker never opens the standalone cache; the operator's
  service supplies verified bases through its private job exchange.
  `ZORN_CACHE=off` disables all reuse for cold qualification.

With the CLI built using `--features bench-managed`, the operator log reports
`zorn_reuse BASE UNITS CHECKED REUSED` after a successful managed patch verification.
`BASE` says whether the captured cache entry was accepted. Unit counters can be
zero when the cold verifier does not record them; they do not replace the
cold/warm artifact and probation comparisons.

Differential qualification:

```sh
cd compiler
cargo test -p zorn-check --test reuse     # every conformance patch case and the vectors, cold vs warm
cargo test -p zorn-cli --test reuse_cli   # cold and warm operations on two equivalent live hosts
cargo test -p zorn-cli --lib reuse_store  # corrupt, truncated, foreign, linked and shared packs
```

`zorn-check/tests/reuse.rs` compares canonical IR bytes, source, manifest, body hashes, span map,
structured diagnostics with fixes, migration plans and checked migrations, and the elaborated
program including destruction schedules, for: all 65 conformance patch cases (with and without
certificates); a local body edit; a 33-caller signature edit (parameter rename, all units
revalidated) and an incompatible result type (33 inherited rejections); field layout, state
migration, capability escalation and grant, invariant replacement and an ill-typed invariant,
a same-schema repair; moved definitions with a warning; a stale base; change-back to the
original `ir_hash` with a new parent; and foreign, truncated, misplaced and uninternable
certificates. `zorn-cli/tests/reuse_cli.rs` runs verification, a pre-commit invariant failure, a
migrating commit, a stale base and a probation rollback cold against one host and warm against
an equivalent one, and compares results, retained state and history.

### Local-edit measurement

```sh
python3 tests/projects/incremental-proof/measure.py --cpu 7 --pairs 30 --size 50000
```

`measure.py` generates the 50,000-line scaling project (32 modules, two specializations, 4,179
functions, 10.8 MB `ir.json`) and its edited twin, builds the `reuse_bench` example of zorn-check
and checks that the merged program equals the independently composed edited project
(`d0390ac3…`). The base is seeded as the CLI seeds a freshly fetched live program: decoded from
its `ir.json` and verified once. Each sample is a fresh fork of that prepared process verifying
the one-constant edit of `m0::work_0` from the same base; pairs alternate which mode runs first.
The cold path is `verify_patch`, which also finalizes the base; warm is `verify_patch_with`.

Recorded on 2026-12-07 with 30 pairs on logical CPU 7 of a shared 16-CPU host under load
average 25–33 (no idle CPU was available), so absolute times are inflated and noisy. The ratio of
alternating pairs is the meaningful figure.

| | Cold | Warm |
|---|---:|---:|
| Merge and verify, median | 6,030.6 ms | 2,192.9 ms (0.36) |
| p95 / max | 14,173.4 / 18,439.8 ms | 3,690.0 / 8,434.2 ms |
| Peak RSS (includes the prepared input) | 821,152 KiB | 787,664 KiB |
| Unit checks run | 4,179 of 4,179 | 2 of 4,179 (0.05%): the edit and `workload.step`, which has a warning |
| Items encoded / body hashes computed | 4,186 / 4,179 | 2 / 1 (the edit; the cell is always encoded) |

Median warm phases: merge 935 ms (the exact-base digest, canonical base parse and merge), lower
181 ms, check 356 ms (structure, modules, capabilities, declaration comparison and certificate
application), finalize 556 ms (frame, splice, type validation, manifest and canonical source),
capabilities and migration 14 ms. The cold medians are merge 368 ms, lower 163 ms, check 398 ms
and finalize 2,105 ms, plus the base finalization before them. The edited definition has two
direct call sites (`m0::run`, `m1::run`); they keep their certificates because they read only its
unchanged signature. A signature edit revalidates every unit (see the differential tests).

This verifier measurement met the local-edit targets for rechecked bodies (at most 10%) and
merge/verification time (at most 50% of the cold median). It did not measure the native build.
In the CLI the warm path also skips fetching, decoding and finalizing the live IR.

### Managed local-edit measurement

After building the runtime and release CLI binaries with `--features bench-managed`,
run `ZORN_A90_ROOT="$PWD" A90_SIZE=50000 python3 -I tests/projects/incremental-proof/managed_measure.py --cpu 5 --pairs 30 --bin-dir compiler/target/release --host runtime/build/zorn-host --quota 1g`.
Choose an available CPU and meet the [two-principal prerequisites](../../e2e/managed/README.md).
The JSON report includes binary identities, budgets, individual samples, native cache
hits and misses, and median and p95 timings. The host remains running: benchmark-only
private inspections delay dispatch until the selected live tick, and each trial checks
its actual probation tick and state against the numeric oracle. The default 15,000th
tick gives the 180-second build budget time to complete. Synchronization is timed
separately; tracing and RSS sampling overhead
remain in the measured intervals.

## Native build

For ordinary cells with at least 32 user functions, the qualified system GCC/Clang profile
can compile user functions in groups and link them with fresh hooks and descriptor metadata.
In the split build, a call across groups binds to a hidden definition in the **new** generation,
not the active one. A body edit need not rebuild its callers when their compiler input stays
identical. A changed prototype, layout, import assignment or trap-site number that changes a
group's input invalidates that group. The bundle still contains the complete deterministic C
projection. Migrations, REPL units, instrumented builds and custom compiler launchers retain
the single-translation-unit path.

`$XDG_CACHE_HOME/zorn/native-fragments` (default `~/.cache/zorn/native-fragments`) holds only
compiler-owned object/stack-report pairs. Keys include the preprocessed compiler input,
target, ordered flags, driver command expansion, compiler/back-end/assembler and their dynamic
libraries. An unknown profile is not cached. Each private slot is replaced atomically only
after a successful qualified bundle build; 256 slots of at most 2 MiB plus one publication
temporary bound storage. `ZORN_CACHE=off` disables reuse. A missing, foreign, truncated or
wrong-key entry triggers compilation, not a loader exception. In managed builds the
operator's compiler service exchanges bounded, validated fragments with each confined
worker. The worker's cache is private scratch; only a completed job can populate the
operator-owned cache. No client chooses a cache path or supplies object files.

Every build links the full candidate and qualifies that binary's stack and symbols. The host
checks the current lineage, imports, layout and grants before probation, as on a fresh build.
`ZORN_NATIVE_TIMINGS=/path/to/new-report.jsonl` writes one timing record after a successful
bundle build, without overwriting existing files. Codegen measures C generation after patch preparation; compile includes cache reads and
preprocessing. Link and qualification are separate in split builds. In a single-driver build
compile includes link.

With `bench-managed`, the operator log includes `zorn_native` records containing
the native phase timings and hit/miss counts for each successful managed build.

`python3 tests/projects/incremental-proof/window.py` edits a live rule with three probation
ticks on a private Xvfb display. It checks the original XID and window handle and samples the
pixel colors before and after the edit. In one pair per compiler, cold/warm apply took
543/313 ms on GCC and 536/554 ms on Clang; each warm build reused five of seven units.
The maximum observed pixel-transition gaps were 17.33/17.28 ms and 19.23/18.31 ms,
respectively. The observer samples roughly every 2 ms; these are not physical scanout timings.

For the window test, build the release `zorn` CLI, `runtime/build/zorn-host` and
`make -C providers/window` first. The observer uses Xvfb, Xlib and the software renderer.
To check the fragmented patch in each real, confined compiler worker:

```sh
(cd compiler && cargo test -p zorn-cli --test managed_build \
  confined_split_patch_matches_standalone_with_both_compilers -- --ignored --exact)
```

### Scaling project: changed work

```sh
python3 -B tests/projects/incremental-proof/native.py --size 500 --pairs 1
python3 -B tests/projects/incremental-proof/native.py --size 500 --controls-only
python3 -B tests/projects/incremental-proof/native.py --size 50000 --pairs 1
```

The 500-line controls truncate the base cache entries, use a cache root that is a file, and
seed from the other C compiler. Each of these, and the cache-disabled control, compiled all
seven units and committed the same source, bundle hash and expected edited state on both
compiler profiles.

In the 50,000-line two-compiler comparison, both compilers produced the edited first-step
value `14496035163458006612`, identical cold/warm source and bundle hash. The local rule
edit reused 16 groups and compiled two units including metadata. The cross-cutting edit
changed a declared parameter and a caller; all 18 units missed. One pinned pair per case,
with competing system load; these are observations, not tail estimates:

| Compiler and edit | Cold apply (s) | Warm apply (s) | Warm compile (s) | Warm link (ms) | Warm qualification (ms) |
|---|---:|---:|---:|---:|---:|
| GCC 16.2.1, local | 35.02 | 10.81 | 2.61 | 53 | 194 |
| GCC 16.2.1, cross-cutting | 41.80 | 75.58 | 61.76 | 46 | 168 |
| Clang 23.1.5, local | 45.98 | 11.36 | 1.80 | 66 | 217 |
| Clang 23.1.5, cross-cutting | 36.89 | 20.30 | 11.49 | 59 | 207 |

Apply includes live transport and probation. A miss does not promise a speedup: the GCC
cross-cutting trial was slower with lookup enabled. The clock-instrumented large variants
observed maximum **step-entry** gaps of 47.62/47.84 ms (cold/warm GCC) and 59.74/56.47 ms
(Clang); these are not window presentation measurements.

### Paired local-edit qualification

```sh
python3 -B tests/projects/incremental-proof/native.py --size 50000 --pairs 30 \
  --compiler gcc --scenario body --cpu 0
```

Select an allowed logical CPU on the measurement host. Each comparison starts a new host
from the base bundle and alternates cold-first and warm-first ordering. Warm trials copy
only the base cache; no measured candidate seeds another trial. The local rule has two
direct callers and one additional transitive caller. Apply timing includes the exact-base
live operation and one probation tick. Native phase timings cover only the intervals defined
above. Peak RSS is the `wait4` high-water mark for `apply`, not a sum over concurrent processes.

GCC 16.2.1, 30 pairs pinned to CPU 0; load averages at start 26.56/19.98/18.90.
The warm build reused 16 groups and compiled two units in every pair. Every edited
generation matched its independent cold trial's canonical source, bundle hash and expected state.

| Interval (ms) | Cold median | Warm median | Cold p95 | Warm p95 |
|---|---:|---:|---:|---:|
| Complete apply | 42,286 | 11,040 | 98,250 | 45,441 |
| C generation after patch preparation | 846 | 862 | 1,952 | 2,734 |
| Native compile, including cache work | 31,377 | 2,766 | 88,002 | 7,288 |
| Final link | 58 | 60 | 97 | 110 |
| Final qualification | 217 | 225 | 440 | 773 |

Median warm apply was 26.1% of cold. Peak RSS increased from 979,040 to 1,015,720 KiB.
The compile saving accounts for most of the median difference; neither the link nor the
qualification was skipped. The end-to-end ratio includes verifier reuse and live transport,
so it is not a measurement of native compilation alone.
