# Benchmarks (`bench/`)

For **cross-language** measurements and adapter tests, use [the shared Docker environment](docker/README.md): `bench/docker/run.sh test`. The native suite below is separate.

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

`bench/run.sh` needs a built `agentlang` and `agentlang-host` (`make all`), gcc and/or clang,
python3 and cargo (offline). Environment: `AGENTLANG` (default
`compiler/target/debug/agentlang`; the reference run used the release build), `AGENTLANG_HOST`
(default `runtime/build/agentlang-host`), `BENCH_BUILD` (private build directory, default the
ignored `build/bench`), `BENCH_CPU` (CPU to pin steady-state runs to).

**Policy.** Benchmarks fail only on errors: a build or run error, a missing row or unit in the
output, or a workload that does not reach the result of its C reference. Budgets are targets
and are reported as `within_budget`, never enforced. Every exceeded budget has a follow-up
ticket (see RESULTS.md).

## Parts

| Part | Entry point | Measures | Method |
|---|---|---|---|
| Steady state | `steady/steady.py` with `harness/bench_host.c`, `programs/*.al`, `ref/*.c` | ticket items 1–3 and the snapshot clone of item 6 | [steady/NOTES.md](steady/NOTES.md) |
| Latency | `latency/` (standalone Cargo package `al-bench-latency`, linked against the compiler crates) | items 4, 5 and `eval` / checkpoint of item 6, against real `agentlang-host` processes | [latency/NOTES.md](latency/NOTES.md) |
| Merge and report | `run.sh`, `report.py` | machine description, schema validation, table | below |

**Project authoring.** Run `cargo build --manifest-path compiler/Cargo.toml --release --locked -p al-cli --bin agentlang`, then `python3 -B bench/project_authoring.py` (or set `AGENTLANG` to that binary). It times fresh CLI processes over warm files: `check` of one file vs. its three-member project, `pack`, offline `diff` of the documented FIFO edit, and a native project `build` into a private output directory. One warm-up and 21 measured samples per case, rotating order, monotonic wall time through stdout receipt; oracle checks are outside the timed interval. No daemon, live patch, latency threshold or claim about other machines.

**Managed production boundary.** Run the following on an unprivileged operator account with
the [two-UID launcher prerequisites](../examples/managed-counter/README.md#prerequisites).
Run the production and ASan/UBSan profiles separately; each JSON report contains its own
standalone comparison using that exact host binary. `bench/run.sh` remains a separate baseline:

```sh
cargo build --manifest-path compiler/Cargo.toml --release --locked --workspace --features al-cli/bench-managed
make -C runtime all
make -C runtime BUILD=build/asan SANITIZE='-fsanitize=address,undefined -fno-omit-frame-pointer -g -O1' all
AGENTLANG="$PWD/compiler/target/release/agentlang" bench/run.sh --json > standalone.json
AGENTLANG_BIN_DIR="$PWD/compiler/target/release" examples/managed-counter/run.sh --bench-managed > managed-production.json
AGENTLANG_BIN_DIR="$PWD/compiler/target/release" AGENTLANG_HOST="$PWD/runtime/build/asan/agentlang-host" examples/managed-counter/run.sh --bench-managed > managed-asan.json
```

A successful run outputs one `agentlang.managed-boundary-benchmark/v1` JSON object, including host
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

**Checkpoints.** The [durable checkpoint benchmark](checkpoint/README.md) measures ALSTATE1
write/read throughput, `fsync`, journal replay, cold restore and peak RSS for String, Bytes, Seq,
payload-enum and Arena states from 1 KiB to 100 MiB on tmpfs and a real filesystem.

**Cross-language kernels.** The [Are We Fast Yet? comparison](cross-language/README.md) runs
Sieve, Queens and Mandelbrot in agentlang, C++, Rust, Zig, optional Java and Python on one pinned CPU.

**Compiler scaling.** The [multi-module benchmark](COMPILER-SCALING.md) generates projects
from 500 to 50,000 lines and measures compiler stages, a one-function patch, full builds,
and equivalent programs in five reference compilers in the shared container. The original
two-binary checker audit remains available as `python3 -IB bench/check_scaling.py BEFORE_CLI
AFTER_CLI --cpu 5`; its [audit run](check-scaling-reference.json) compares `584f1b3` and `41e410e`.

`bench/programs/state.al.tmpl` is the shared sized state: `{{N}}` arena elements of 32 bytes,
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
`agentlang_rt.h`, entry checks and back-edge polls by deleting their lines from a private copy
of `generated.c`. Shipped code and `runtime/include/agentlang_rt.h` are never changed, and
every textual edit must match exactly, so a change in the header or the generator fails the
benchmark instead of silently measuring something else.

## Output (`bench/run.sh --json`)

One object. All durations carry their unit in the key (`_ns`, `_ms`, `_s`); `{median, p95}`
pairs are over the stated number of runs.

| Key | Content |
|---|---|
| `mode`, `elapsed_s`, `machine` | `quick` or `full`; wall time; CPU model, cores, OS, gcc / clang / rustc versions, commit |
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
