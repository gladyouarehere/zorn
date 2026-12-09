# Benchmarks (`bench/`)

For **cross-language** measurements and adapter tests, use [the shared Docker environment](docker/README.md) and run the checks for the changed workload. The native suite below is separate.

What the design claims and what it costs (ticket tk-fe5ae0): the steady-state overhead of
traps, safepoints and stack checks, the fixed cost of a guarded tick, patch latency broken
down by phase, the pause a running application sees across a patch, and the cost of
snapshots, `eval` and checkpoints as a function of state size. The numbers of one reference
run and their reading are in [RESULTS.md](RESULTS.md); the raw document of that run is
[reference-run.json](reference-run.json).

```sh
make bench                 # full run, prints the table (about 90 s once built)
bench/run.sh --json        # the same, one JSON document on stdout
bench/run.sh --quick       # small run (under 60 s); part of `make test`
```

`bench/run.sh` needs a built `zorn-host` (`make all`), gcc and/or clang, python3 and
cargo (offline). Quick mode uses the debug CLI built by `make all`; full mode builds and uses
`compiler/target/release/zorn`. `ZORN` overrides the CLI in either mode; since the
build profile of an arbitrary executable is not known, the report records it as `unknown`.
Other environment settings: `ZORN_HOST` (default `runtime/build/zorn-host`),
`BENCH_BUILD` (private build directory, default the ignored `build/bench`), and `BENCH_CPU`
(CPU to pin steady-state runs to).

**Policy.** Benchmarks fail only on errors: a build or run error, a missing row or unit in the
output, or a workload that does not reach the result of its C reference. Budgets are targets
and are reported as `within_budget`, never enforced. An exceeded budget for one of Zorn's own
operations gets a follow-up ticket (see RESULTS.md). A gap against C or another language is
recorded in [DESIGN.md §10.9](../DESIGN.md#109-comparative-performance-one-case-at-a-time)
and is ticketed only when it becomes the single focus case.

### Short loop: one checked case against C

`bench/docker/run.sh focus -- --list` lists the cases: the steady kernels `arith`, `arrays`,
`calls`, `matrix` and `particles`, and any family added under
[`steady/cases/`](steady/cases/README.md). Choose one allowed CPU (`taskset -pc $$`). Prepare
once per checkout and image. This step is untimed and may build the image and download
crates. Capture the unmodified baseline, make **one** compiler or runtime change, run its
correctness tests, then repeat on the same core and image:

```sh
bench/docker/run.sh focus --prepare -- calls
out=$(mktemp -d)
bench/docker/run.sh focus --cpu 5 --io-dir "$out" -- calls > "$out/base.json"
# After the change:
bench/docker/run.sh focus --cpu 5 --io-dir "$out" -- calls --baseline /io-work/base.json > "$out/candidate.json"
jq '{summary, comparison, command_wall_s, phases_s}' "$out/candidate.json"
```

The container incrementally builds the debug **compiler** offline on the available cores.
It still emits the production, checked `-O2` **program**. Only the selected bundle, its
hand-written C17 control and the driver are built, in parallel, with the same C compiler.
Six pairs alternate which side goes first, pinned to the selected CPU, and use the same
input and work. Every sample must pass the case's independent oracle, and results and end
states must agree between the sides and across rounds. For the kernels each side starts
fresh, checks the three-step oracle, warms up, then times 40 steps.

`pairs_ns_per_unit` holds `[Zorn, C]` in round order. `unit` and `units` name the timed work
of one sample. `summary.ratio_vs_c` is the median of the **paired** ratios: ≤1 is C speed
for that workload, and <1 within the range is not evidence that Zorn is faster.
`timed_kernel_s` is the timed work. `phases_s` splits startup, compiler build, case build
and timing. `command_wall_s` is command start to complete JSON, including container
teardown. A warm run takes 3–10 s; `calls` takes about 3 s.

**Deadline.** The command fails after 50 s (`BENCH_FOCUS_DEADLINE_S`), and cleanup is
bounded, so it ends below 55 s. The runner stops its commands 2 s before the deadline, and
a watchdog then kills the container. A timeout (exit 124), an error (exit 1) or a missing
image or developer compiler (`not_prepared`, exit 3) prints one JSON diagnostic and no speed
result, and leaves no process or container behind. The timed command never builds the image,
downloads crates or reuses a stored measurement.

`advance` means the checked median **and** paired ratio improved by at least 10%, the ratio
ranges do not overlap, and the C median moved by at most 5%. A baseline from a different
case, format, toolchain, image, CPU, fixture, source or result is an error; `hold` is a
valid measurement, not a flaky test failure. On `hold`, inspect the pairs or remeasure the
baseline on a quiet core instead of expanding the run. On `advance`, try a related kernel
and the affected Linux application before spending time on the full qualification. Never
remove overflow, bounds, stack or safepoint checks to pass this screen. This is a triage
rule, not statistical proof or a change to the release budgets below.

The [cross-language ECS simulation](cross-language/ecs/README.md) compares tick latency
and peak memory for 100,000 and 1,000,000 entities in the shared benchmark container.
The [structured-format benchmark](cross-language/structured/README.md) checks complete
tree round trips and measures parsing and serialization across seven languages.

## Live-edit regression gate

```sh
make bench-live-edit-smoke
```

This model-free gate runs the compact scorer, blind-scene, grader, scaling and
frame-pacing correctness tests. It checks the fixed good and missing-sample
fixtures and an intentional wrong-scope mutation, then emits one
`zorn.live-edit-regression/v1` JSON object on stdout. It is also part of `make test`.
No model or paid service is invoked. The reference is
[`live-edit/reference-run.json`](live-edit/reference-run.json): its synthetic
plan and trace are in [`live-edit/fixtures`](live-edit/fixtures/). Reproduce the
complete scored reference with:

```sh
python3 -B bench/live-edit/score.py bench/live-edit/fixtures/plan.json bench/live-edit/fixtures/trace.json
```

The reference includes a timeout, a late success and controls; it is not evidence
that a real edit meets one second. The earlier real small and large measurements,
including resource failures, are retained in the
[live-edit protocol](live-edit/PROTOCOL.md#large-corpus-scaling-profile).

### Paired native / nightly profile

On one dedicated Linux machine, prepare two clean checkouts and schedule:

```sh
make bench-live-edit-nightly LIVE_EDIT_BASE=/path/to/base-checkout \
  LIVE_EDIT_CANDIDATE=/path/to/candidate-checkout LIVE_EDIT_OUT=/path/to/new-results
```

`LIVE_EDIT_OUT` must not exist. Both revisions build and run the same no-model
Grid Runner trial seeds, the 1k/100k/million-line corpus, and all four 320×200,
1080p, 4K and 8K frame-pacing conditions (with and without an edit and inspector).
The paired held-out seed is drawn once before either revision; record it or set
`LIVE_EDIT_ARGS='--seed 12345 --timeout 120'` to reproduce a pair. The managed
route needs the [two-UID launcher prerequisites](../examples/managed-counter/README.md#prerequisites).
This profile can be resource-intensive and is deliberately absent from ordinary CI.

The output directory retains `run.json`, every command's stdout/stderr, frozen
plans and traces, incremental scaling reports, raw pacing samples and `report.json`.
Failed commands do not skip later lanes. Missing or unsupported tiers, timeouts,
wrong scopes and failed controls remain visible and make the relevant comparison
ineligible; a nonzero exit is not a timing pass. The report retains the scorer's
per-class hit-latency distributions, within-one-second denominators and outcomes,
and per-stage p95/p99/max frame gaps and sample counts. Host, revision, seed,
model, index state, workload and quality controls must match; unlike artifact
hashes, the two revision IDs are expected to differ. Dirty checkouts, missing
host/toolchain provenance and mismatched plans are not comparable.

The frame test uses real native-size buffers on the measured CPU with an SDL/Xvfb
software surface; it does **not** measure GPU rendering or physical scanout. A
missing display or insufficient 4K/8K resources remains a missing-proof result.
Capture conditions, load and observer limits are in each raw report. The generated
`history.json` uses the existing benchmark-history archive format; merge it with
other archives via `bench/history.py report` as described below. A single pair
cannot establish a statistical regression alert.

Additional games register their driver in `GAMES` in `live-edit/regression.py`.
The driver must accept the same paired-seed options, emit the frozen plan and
independent trace in the existing scoring format, and retain every planned trial.

## Parts

| Part | Entry point | Measures | Method |
|---|---|---|---|
| Steady state | `steady/steady.py` with `harness/bench_host.c`, `programs/*.zorn`, `ref/*.c` | ticket items 1–3 and the snapshot clone of item 6 | [steady/NOTES.md](steady/NOTES.md) |
| Latency | `latency/` (standalone Cargo package `zorn-bench-latency`, linked against the compiler crates) | items 4, 5 and `eval` / checkpoint of item 6, against real `zorn-host` processes | [latency/NOTES.md](latency/NOTES.md) |
| Merge and report | `run.sh`, `report.py` | machine description, schema validation, table | below |
| Stereo audio DSP | `cross-language/audio_bench.py` | cross-language rendering throughput and 2.67 ms callback budget | [Audio benchmark](cross-language/audio/README.md) |

**Project authoring.** Run `cargo build --manifest-path compiler/Cargo.toml --release --locked -p zorn-cli --bin zorn`, then `python3 -B bench/project_authoring.py` (or set `ZORN` to that binary). It times fresh CLI processes over warm files: `check` of one file vs. its three-member project, `pack`, offline `diff` of the documented FIFO edit, and a native project `build` into a private output directory. One warm-up and 21 measured samples per case, rotating order, monotonic wall time through stdout receipt; oracle checks are outside the timed interval. No daemon, live patch, latency threshold or claim about other machines.

**Managed production boundary.** Run the following on an unprivileged operator account with
the [two-UID launcher prerequisites](../examples/managed-counter/README.md#prerequisites).
Run the production and ASan/UBSan profiles separately; each JSON report contains its own
standalone comparison using that exact host binary. `bench/run.sh` remains a separate baseline:

```sh
cargo build --manifest-path compiler/Cargo.toml --release --locked --workspace --features zorn-cli/bench-managed
make -C runtime all
make -C runtime BUILD=build/asan SANITIZE='-fsanitize=address,undefined -fno-omit-frame-pointer -g -O1' all
ZORN="$PWD/compiler/target/release/zorn" bench/run.sh --json > standalone.json
ZORN_BIN_DIR="$PWD/compiler/target/release" examples/managed-counter/run.sh --bench-managed > managed-production.json
ZORN_BIN_DIR="$PWD/compiler/target/release" ZORN_HOST="$PWD/runtime/build/asan/zorn-host" examples/managed-counter/run.sh --bench-managed > managed-asan.json
```

A successful run outputs one `zorn.managed-boundary-benchmark/v1` JSON object, including host
SHA-256, principal UIDs, raw samples, nearest-rank p50/p95/p99, absolute deltas and ratios.
It uses the launcher's real subordinate UID, confined build, private host channel and
quota-limited tmpfs; no single-UID fallback is allowed. A warmup and 21 fresh-store samples
are taken for each patch kind, with 101 RPC samples per store after five warmups. For a smoke
run, set `MANAGED_BENCH_SAMPLES` and `MANAGED_BENCH_RPC_SAMPLES` to positive integers; small
counts do not give meaningful tail percentiles. Tests: `python3 -B -m unittest discover -s bench -p test_managed_latency.py`.

The seed has 32,768 four-u64 arena elements (1 MiB occupied payload). Both hosts run with
64 MiB per allocation domain, a 200 ms deadline, durable stores on the same tmpfs, full
snapshots and one probation tick. After each managed submission, the benchmark submits its
exact committed native artifact to a fresh standalone host and compares the managed private
host patch round trip with the standalone RPC round trip. It also compares the managed agent
CLI's full source submit with a standalone CLI patch that builds the same source, and records
the confined build interval separately. Each result, arena contents, migration, receipt and
restored generation is checked. Timings are observations, not pass/fail budgets.

Persistent RPC clients time send through complete reply in the appropriate agent/operator UID;
`state` reads the same marker. Standalone `inspect` requests the host's brief response and
managed `inspect` requests the service response; their contents and work differ. The managed
agent and operator endpoints do not expose manual `tick` ([DESIGN.md §8.5.1](../DESIGN.md#851-managed-single-cell-updates-v02-release-contract)).
The report measures standalone `tick` on a paused host and explicitly leaves the managed value
and comparison null after checking that the managed request is refused. Checkpoint compares
the standalone host and operator RPC; restore compares standalone CLI start-to-ready with the
managed supervisor and host start-to-ready. Graceful shutdown writes another checkpoint before
restore. RSS is instantaneous `/proc` VmRSS, reported for the standalone host, managed host,
daemon, and host-plus-daemon sum; shared pages can be counted twice. The delta of percentiles
compares distributions and is not a paired causal measurement. Process starts, credentials,
protocols, durable ledgers and scheduler noise make these end-to-end comparisons; they do not
isolate a single instruction-level privilege-switch cost.

**Linux applications.** The [application workloads and release targets](LINUX-APPLICATIONS.md)
measure the game, HTTP server, CLI startup, word count and a live handler edit. Run
`sh tests/e2e/linux-language/perf.sh` to print the checked measurements.

**Checkpoints.** The [durable checkpoint benchmark](checkpoint/README.md) measures ZRSTATE1
write/read throughput, `fsync`, journal replay, cold restore and peak RSS for String, Bytes, Seq,
payload-enum and Arena states from 1 KiB to 100 MiB on tmpfs and a real filesystem.

**Cross-language kernels.** The [Are We Fast Yet? comparison](cross-language/README.md) runs
Sieve, Queens, Mandelbrot and Permute in Zorn, C++, Rust, Zig, optional Java and Python on one pinned CPU.

**Compiler scaling.** The [multi-module benchmark](COMPILER-SCALING.md) generates projects
from 500 to 50,000 lines and measures compiler stages, a one-function patch, full builds,
and equivalent programs in five reference compilers in the shared container. The original
two-binary checker audit remains available as `python3 -IB bench/check_scaling.py BEFORE_CLI
AFTER_CLI --cpu 5`; its [audit run](check-scaling-reference.json) compares `584f1b3` and `41e410e`.

`bench/programs/state.zorn.tmpl` is the shared sized state: `{{N}}` arena elements of 32 bytes,
instantiated with N = 32 / 32768 / 3276800 for nominal 1 KiB / 1 MiB / 100 MiB, and an O(1)
`step` that records the longest gap between two ticks through the `clock` capability.

## Workloads and what they stress

| Workload | `step` | Stresses |
|---|---|---|
| `arith` | 400 000 LCG iterations folded into an accumulator | checked `add` / `mul`, shifts |
| `particles` | 24 sub-steps over 4096 particles in an `Arena<P>` with a partner `Option<Handle<P>>` | arena generation checks, f64 math |
| `calls` | `fib(25)` and a 2000-deep recursion | function-entry stack check and poll |
| `arrays` | 48 passes over a `[u64; 4096]` with data-dependent indices | bounds checks |
| `matrix` | 64×64 f64 matrix product, 3 times | back-edge safepoints in nested counted loops |
| `empty` | nothing | the fixed cost of a guarded tick |

Each workload has a hand-written C reference (`ref/<name>.c`) compiled with gcc and clang at
`-O2`. Overhead is attributed by recompiling the cell's own `generated.c` with individual
checks removed — overflow, bounds and handle checks through a private copy of
`zorn_rt.h`, entry checks and back-edge polls by deleting their lines from a private copy
of `generated.c`. Shipped code and `runtime/include/zorn_rt.h` are never changed, and
every textual edit must match exactly, so a change in the header or the generator fails the
benchmark instead of silently measuring something else.

## Output (`bench/run.sh --json`)

One object. All durations carry their unit in the key (`_ns`, `_ms`, `_s`); `{median, p95}`
pairs are over the stated number of runs.

| Key | Content |
|---|---|
| `mode`, `cli_build_profile`, `elapsed_s`, `machine` | `quick` or `full`; CLI build profile (`debug`, `release`, or `unknown` for an override); wall time; CPU model, cores, OS, gcc / clang / rustc versions, commit |
| `steady_state[]` | per workload × compiler: `result`, `result_matches_reference`, `ns_per_step` for `checked`, `no_overflow`, `no_bounds`, `no_backedge_safepoint`, `no_entry_check`, `unchecked`, `c_reference`; `ratio_vs_c`; `overhead_share` per check and `unattributed`; `budget_ratio`, `within_budget` |
| `guard[]` | per compiler: CPU `ns_per_call` and `wall_ns_per_call` (median, p95, min, max); batch size/count, ABI and reference conditions; optional endpoint kHz and hardware user-cycle samples. Only reference runs set a Boolean `within_budget`. |
| `snapshot_clone[]` | per state size: `clone_ns_median`, `clone_ns_p95`, `clone_bytes` |
| `patch_latency[]` | per kind (`code_only`, `migrating`) × state size: `phases_ms` for `verify`, `generate`, `compile`, `submit_to_commit`, `total`; `cli_patch_ms_median`; `memory` (payload, copied and charged bytes) and budget up to 1 MiB for code-only |
| `pause[]` | per case (`code_only_full_p0`, `code_only_none_p0`, `code_only_full_p1`, `migrating_p0`, `migrating_p1`) × state size: `max_gap_ms`, `median_max_gap_ms`, `pause_ms` (= gap − tick period), budget up to 1 MiB |
| `eval` | `cli_roundtrip_ms` (includes compiling the unit) and `host_roundtrip_ms` (prebuilt unit) |
| `checkpoint[]` | per state size: `bytes`, `write_ms`, `restore_ms`, `fresh_start_ms` |

Quick mode uses fewer runs and only the 1 KiB and 1 MiB states; it still covers every
workload, compiler, variant, patch kind and pause case.

To render a saved run, pass its mode to `python3 -I bench/report.py --format table --mode full FILE.json`.
The validator requires the current measurement fields. The historical `reference-run.json`
predates `wall_ns_per_call` and `budget_basis`; see [RESULTS.md](RESULTS.md) for that run.

## Budgets (targets, not gates)

| Item | Budget |
|---|---|
| Steady state | ≤ 1.5× the C reference on every workload |
| Guard cost | ≤ 50 ns median **measured thread CPU time** per empty guarded call on the [declared reference setup](steady/NOTES.md#guard-cost). Other runs report measurements only. |
| Code-only patch | submit-to-commit ≤ 5 ms (the C compiler excluded) for states up to 1 MiB; larger states report measurements only ([why](RESULTS.md#100-mib-full-snapshots-scope-of-the-submit-budget)) |
| Pause | ≤ one tick period for states up to 1 MiB |

## Benchmark history and native ARM64 measurements

[Benchmark history](../.github/workflows/benchmark-history.yml) publishes a Markdown
dashboard and a versioned JSON archive in GitHub Actions. The Linux x86-64 and ARM64
jobs measure the steady-state and AWFY workloads on native runners, pinned to one CPU
per job. AWFY compares Zorn, C, C++, Rust, Zig, Go, Java, Node.js and CPython. Each
benchmark checks the result against its oracle. The steady-state job also runs the
generated C and its harness under UBSan before timing the uninstrumented builds.

The portability job uses the production frontend and C generator to emit verified C
for fixed benchmark fixtures. GCC and Clang compile the fixtures with layout assertions
for the existing benchmark harness. The ARM64 measurements cover these workloads and
guard/safepoint costs. Production bundle and host stack qualification remains the
separate x86-64 Linux profile described in [DESIGN.md](../DESIGN.md#6-the-living-artifact-format-code--live-schema-idl).

Reproduce the two-suite job on a native Linux x86-64 or ARM64 machine. Use an allowed
CPU from `taskset -pc $$` in place of 5.

```sh
out=$(mktemp -d)
bench/docker/run.sh --portable --cpu 5 --io-dir "$out" -- \
  sh bench/portability.sh /io-work local-lab "$(date -u +%Y%m%dT%H%M%SZ)"
python3 -IB bench/history.py report "$out"/capture-*.json \
  --json "$out/history.json" --markdown "$out/history.md"
```

The runner captures eight independent invocations per suite and revision. Set
`BENCH_HISTORY_RUNS` inside the container to change the count, for example
`-- env BENCH_HISTORY_RUNS=1 sh bench/portability.sh ...` for one verification run.
The Docker base image, AWFY checkout, Node.js binary, and Go and Zig archives are pinned. The job hashes the
installed Debian package inventory so updated packages start a new comparison series.

### Import and compare other runs

`history.py capture` accepts the steady-state report, the latency package's JSON,
either section of the combined `bench/run.sh --json` output, Linux application JSON,
both modes of `check_scaling.py`, or the AWFY and bytes cross-language reports.
Choose `steady`, `latency`, `linux-application`, `compiler-scaling`, or
`cross-language` as the first argument.

```sh
python3 -IB bench/history.py capture compiler-scaling scaling.json \
  --revision "$(git rev-parse HEAD)" --run-id scaling-session-1 \
  --environment environment.json --output scaling-capture.json
python3 -IB bench/history.py report previous/history.json scaling-capture.json \
  --json history.json --markdown history.md
```

An environment file must identify the comparable setup with `arch`, `cohort`,
`cpu_model`, and `toolchain`. Record the pinned CPU, operating system, tuning,
storage or other workload conditions alongside these fields. Reuse an environment
only for equivalent setups. Each capture needs a unique run ID within its suite.
Use `--captured-at` with the original ISO 8601 timestamp when importing an earlier run.
Captures without comparable environment metadata still appear in the archive and
dashboard.

The dashboard compares each series to the latest earlier revision with compatible
architecture, environment, toolchains and benchmark settings. It uses one summary
per independent capture so repeated timings from a single process contribute one
observation. An alert requires at least eight captures per revision, a one-sided
Mann–Whitney permutation test with Holm-adjusted p ≤ 0.05, and the lower bound of a
seeded 95% bootstrap interval for median worsening above 5%. Median throughput is
tested for a decrease. Other reported measures are tested for an increase. Isolated
slow samples, incomplete baselines and changes within the effect threshold do not meet
the alert criteria. Hosted-runner results should be confirmed with repeat measurements
on a fixed machine when investigating an alert.

Every published history archive contains the normalized observations and can be
supplied as an input to the next report. GitHub Actions carries the latest
default-branch archive forward and keeps raw per-architecture captures for 30 days.
