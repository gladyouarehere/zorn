# Cross-language kernel benchmarks

The [columnar query suite](columnar/README.md) compares predicate filtering,
hash group-by aggregation and hash joins over 1 and 10 million typed rows
across ten implementations, checking every iteration's exact grouped result.

The [dense numeric and graphics suite](numeric/README.md) compares matrix
multiplication, FFT, sphere raytracing and triangle rasterization across ten
implementations, with independent numerical and framebuffer checks. A
[single-round verification run](numeric-verification-run.json) records all
production sizes on one CPU; repeat it for more stable comparisons.
In that container, GCC's `-fopt-info-vec-optimized` reports 16-byte vectors
for the C GEMM inner loop at `-O2 -ffp-contract=off`. A diagnostic compile
of the generated Zorn workload with the same optimization and floating
point settings reports no vectorized loop. This does not isolate the effect of
any single bounds check or safepoint.

The main runner compares four workloads from [Are We Fast Yet? at the measured revision](https://github.com/smarr/are-we-fast-yet/tree/715573ac44d59a449eea593ceb3709fcb6b0cbf1). The upstream C++, Java, JavaScript, Lua, Python and Ruby kernels come from that checkout. The Zorn, Rust, Zig and Go ports, matched adapters, and the [source notices](AWFY-LICENSE.md) are in this directory. Separate runners cover Storage allocation, Json, Towers, Bounce, NBody, Richards, CD, Havlak, DeltaBlue, memory, word count and loopback HTTP.

For fresh-process CLI file I/O and multilingual word-frequency comparisons at 1, 10,
and 100 MiB, see the [word-count benchmark](word_count/README.md).
The [verification run](word-count-verification-run.json) records nine balanced
rounds on a shared host with a Btrfs filesystem and without clearing caches.

| One measured invocation | Input | Verified result |
|---|---|---:|
| Sieve of Eratosthenes | 5,000 flags, mark multiples starting at twice each prime | 669 primes |
| Eight queens | Ten fresh boards, row-ordered backtracking to the first solution | All ten solved |
| Mandelbrot | 130 × 130 pixels, up to 50 iterations per point, pad each final byte | Byte sum 232,154 |
| Permute | Six elements, recursive swap generator that undoes every swap | 8,660 calls |

## Historical reference run

Median microseconds per complete invocation on 6 December 2026. CPU 5 of an Intel Core Ultra 7 255H was pinned throughout. The laptop reported AC power, the `performance` platform profile, the `powersave` governor, and the `performance` energy preference before and after timing. Tools: GCC/G++ 16.2.1, Clang 23.1.5, Rust 1.100.1, and CPython 3.14.10. The full record includes all 216 samples (12 balanced forward/reverse rounds across 6 implementations), execution order, source digests, and compiler settings. [Raw measurements](reference-run.json)

This historical run predates the Zig ports, runtime-sized native ports and C baselines. Re-run the comparison for C ratios; these numbers do not measure the current sources.

A later [GCC/Clang codegen study](codegen-study/README.md) examines Sieve, Mandelbrot and `bench/steady`, including the effects of non-unit-stride safepoint strip-mining and checked-integer helper choices.

A follow-up measures Sieve, Queens and Mandelbrot over four input sizes with per-check ablations and hardware counters on the historical CPU core. [Native gap attribution](codegen-study/ATTRIBUTION.md)

| Workload | Zorn (gcc) | Zorn (clang) | C++ (upstream) | C++ (matched) | Rust | Python | Zorn (gcc) / C++ (matched) |
|---|---:|---:|---:|---:|---:|---:|---:|
| Sieve | 6.55 | 7.54 | 4.53 | 4.47 | 5.76 | 419.45 | 1.46× |
| Queens | 9.29 | 8.26 | 6.89 | 7.53 | 6.80 | 517.90 | 1.23× |
| Mandelbrot | 1,691.79 | 2,035.22 | 1,677.76 | 1,678.77 | 1,672.02 | 45,702.53 | 1.01× |

Key observations from this run:
- **Mandelbrot**: `zorn (gcc)` is within 0.8% of `C++ (matched)` and 1.2% of `Rust`, while `zorn (clang)` is 21% slower than GCC.
- **Sieve**: `zorn (gcc)` is 1.46× `C++ (matched)` and 1.14× `Rust`; `zorn (clang)` is 1.69× `C++ (matched)`.
- **Queens**: `zorn (clang)` is 1.10× `C++ (matched)` and 1.21× `Rust`; `zorn (gcc)` is 1.23× `C++ (matched)` and 1.35× `C++ (upstream)` (where G++ 16 self-inlines recursive `Queens::place_queen` under `-fvisibility=hidden`).

Each row describes its named workload and machine profile, not a universal language ratio.

## Reproduce the comparison

Use [the shared Linux benchmark image](../docker/README.md) from the repository root. It contains the pinned upstream sources and JDK and builds Zorn alongside the reference languages. Choose a CPU in your affinity mask (5 below).

```sh
bench/docker/run.sh test
bench/docker/run.sh --cpu 5 -- python3 -IB bench/cross-language/run.py /opt/awfy > run.json
```

The runner builds before timing and rotates all available implementations over balanced forward/reverse rounds (default: twice the implementation count). Each native sample starts a fresh process, validates one invocation, and warms up before timing. Native batches use 128 warmup / 2,048 timed sieves, 64 / 1,024 sets of ten queen solves, 4 / 8 Mandelbrot images, or 64 / 1,024 permutation runs. Startup, compilation, loading, and the first validation fall outside those timers. The result is checked again after the batch. All child processes inherit the selected CPU affinity.

The JSON records the Zig version, target and compiler flags, source digests, and separate samples for both modes.

The JSON reports `zorn_c_ratio` for each workload: Zorn built with GCC or Clang at `-O2` divided by its same-compiler C baseline at `-O2` and separately at `-O3`. Ratios greater than one mean Zorn took longer. `-O3` is an optimization reference, not the backend's shipping optimization level.

### .NET, SBCL and OCaml

The main runner also detects the .NET SDK, SBCL and `ocamlopt` independently.
When present it builds CoreCLR with tiered compilation enabled, NativeAOT,
an SBCL native executable, and an OCaml native executable before timing.
An installed toolchain that fails to build is an error, not a skipped result.
The shared benchmark image supplies all three toolchains and the NativeAOT
compiler packs.

The C# adapter reuses the vendored AWFY C# kernels from the pinned revision;
member visibility was changed to accept runtime inputs and check the resulting
arrays and boards. SBCL and OCaml use matched ports. All four check the oracle
on every invocation, including warmup and steady-state calls. Sweep mode uses
runtime-sized matched kernels.

Each workload's `compiled` entries report cold startup through a ready marker,
cold process-to-first-result time, the first invocation, the warmup curve,
steady-state median and p95, and
process peak RSS. The top-level `compiled.builds` records versions, build flags,
and artifact sizes. CoreCLR's size includes its apphost, assembly and runtime
configuration but excludes the shared .NET runtime; NativeAOT and OCaml sizes
are executable sizes, and the SBCL executable includes its saved runtime image.
SBCL timings use its internal real-time clock and retain its clock resolution.
The warmup stability flag is a heuristic, not evidence that a JIT cannot
recompile later. `--dynamic-warmup` and `--dynamic-samples` also override these
adapters' budgets.

### Hardware counters

```sh
bench/docker/run.sh --cpu 5 --pmu -- \
  python3 -IB bench/cross-language/run.py /opt/awfy --cpu 5 --pmu --workload sieve > sieve-pmu.json
```

The runner's `--pmu` opts into Linux hardware counters for Zorn and the C,
C++, Rust and Zig variants run through `bench_host step` or `ref`. Counters
count user-space activity on the benchmark thread. The host reads each open
counter once before the start timestamp and once after the end timestamp of
each batch. Warmup and the checksum checks fall outside the snapshots.

Each measured point includes a `pmu` entry for every variant. For instrumented
variants, `batches` tracks the timing samples in round order, and
`available_batches` counts usable samples for each metric. Each event reports a
raw batch delta, enabled and running nanoseconds, and a `scaled` estimate
equal to `raw * enabled_ns / running_ns`. IPC divides scaled instructions by
scaled cycles when both counts are available and cycles are nonzero.
`conditional_branches` uses a model-specific retired conditional branch event
on supported Intel and AMD Zen CPUs with single-CPU affinity. `branch_misses`
uses Linux's generic retired branch misprediction counter. `l1d_loads`,
`l1d_load_misses` and `llc_load_misses` use the PMU's read-side cache events.
An event can be `null` due to kernel permissions, missing PMU support, or no
counter runtime during the batch. Go, Python, Java and script variants have a
`null` PMU entry because their timing adapters run separately.

### Multi-size scaling

```sh
bench/docker/run.sh --cpu 5 -- python3 -IB bench/cross-language/run.py /opt/awfy --cpu 5 --sweep > sweep.json
```

The sweep uses runtime sizes with one build per workload and implementation. Every
size runs the same balanced rotation, including Zorn, C, C++, Rust, Zig, Go,
Java, JavaScript, TypeScript, Lua, Python and Ruby. It uses matched C++, Java, JavaScript and TypeScript because their upstream Sieve, Queens and Permute
entry points have fixed sizes. Lua, Python and Ruby use size-aware adapters for
the upstream Sieve, Mandelbrot and Permute kernels and a size-aware Queens port.
The single-size command still runs the original upstream entries.

| Workload | Sizes | Unit of work | Independent oracle |
|---|---|---|---|
| Sieve | 5,000, 50,000, 500,000, 5,000,000, 33,554,432 flags | Flag fills, reads, and marking stores | Odd-only prime sieve that starts marking at each prime's square |
| Queens | 4, 8, 10, 12 rows and columns | Candidate row checks over ten first-solution searches | Bit-mask search with projected diagonals, counting the row checks of the timed traversal |
| Mandelbrot | 130, 220, 500, 1,000 pixels per side | Escape-loop iterations | AWFY recurrence with a direct sum of escaped bit weights and an iteration count |
| Permute | 6, 7, 8 elements | Recursive `permute` calls | Sum of falling factorials: depth *d* of the recursion holds (*n* + 1)! / (*n* + 1 − *d*)! calls |

The runner computes each oracle checksum and work count outside the timers. It
compares the checksums collected before warmup and after timing against the
oracle for that size and aborts on a mismatch. Native Sieve resets exactly the active
prefix on each call. Java and the dynamic runtimes allocate a new flag buffer per call. Native,
dynamic runtime, and Java iteration budgets shrink in proportion to work above the
historical input, with a minimum of one. The Java stability fields remain
important at larger sizes, where the warmup cap can be too short to establish
stability. Script warmup and sample counts scale by the same work ratio. The
runner reports the required multiple when `--rounds` cannot form a full rotation.

The sweep's JSON schema is identified by `sweep.schema_version: 1`. The top-level
`sweep.cpu_caches` records the selected Linux CPU's data and unified caches,
including `level`, `type`, and `capacity_bytes` when sysfs exposes those values.
Each `workloads.<name>` contains:

| Field | Contents |
|---|---|
| `work_unit` | `flag_operations`, `candidate_row_checks`, `escape_iterations`, or `permute_calls` |
| `points` | Ordered by size. Each point has the single-size report fields (including `expected`, `order`, raw `ns_per_invocation`, `median_ns`, ratios, and Go, Java, script and dynamic runtime telemetry), plus `work_units` and `working_set_bytes`. The latter is the native Sieve flag footprint and is `null` for Queens, Mandelbrot and Permute. Dynamic arrays can use more storage. Per-point batch budgets include Java, scripts and dynamic runtimes in sweep mode. |
| `fits` | Per-implementation ordinary least squares fit of median nanoseconds against work units. Reports `intercept_ns`, `ns_per_work_unit`, and `r_squared` (`null` for constant timing). |
| `intervals` | Each adjacent pair's `from_size`, `to_size`, and per-implementation `ns_per_work_unit` (change in median time divided by change in work). `crossed_cache_levels` lists capacities at least as large as the starting footprint and smaller than the ending footprint. It is `null` when there is no footprint estimate or cache data. |

Compare the fitted intercepts for fixed per-call cost, including cell entry and
guard dispatch, and the slopes for incremental loop cost. The intercept is an
extrapolation that includes all fixed work in the invocation. Examine the
interval slopes around the selected CPU's L1, L2, and L3 capacities for changes
that a single global fit can hide. The cache annotations describe nominal
capacity crossings. Timing and JVM effects can also change the slopes.

### Permute recursion

AWFY's Permute counts the calls of a recursive generator. `permute(n)` calls
`permute(n - 1)`, then for each `i` from `n - 1` down to 0 swaps elements
`n - 1` and `i`, calls `permute(n - 1)` again and swaps the two elements back.
Six elements take 8,660 calls and 10,078 swaps per invocation.

The Zorn, C, matched C++, Rust, Zig, Go, matched Java and matched JavaScript
ports keep the counter and the array in one record that the recursion updates by
reference, as the upstream object does with its fields. The native ports use an
inline array of 11 `i32` elements; Zorn passes the record as an `inout`
borrow, and its swap remains a separate checked function like AWFY's `swap`. The
size comes from runtime state or the command line. Each port fills the active
prefix with 0, 1, …, *n* − 1 and checks after the recursion that every element
is back in its place. It reports the count only when the array is restored,
and 0 otherwise. AWFY's zero-filled array cannot reveal a lost or misdirected
swap; with distinct elements, the result depends on the swap stores. Rust, Zig
and matched C++ also place optimization barriers before and after the recursion.

The upstream C++, Java, JavaScript, Lua, Python and Ruby entry points fix the size at six.
The JavaScript, Lua, Python and Ruby adapters also check that the upstream array
is still zero-filled after each run. In sweep mode, Lua, Python and Ruby run the
upstream recursion on distinct elements and check the restored array. Eleven elements take
823,059,745 calls, the largest count that fits AWFY's 32-bit counter, so the
matched ports reject larger sizes. The Zorn cell states this bound as its
invariant.

```sh
bench/docker/run.sh --cpu 5 -- python3 -IB bench/cross-language/run.py /opt/awfy --cpu 5 --workload permute > permute.json
bench/docker/run.sh --cpu 5 -- python3 -IB bench/cross-language/run.py /opt/awfy --cpu 5 --workload permute --sweep > permute-sweep.json
```

The first command times all implementations at six elements. The second
measures matched implementations at 6, 7 and 8 elements (8,660, 69,281 and
623,530 calls), with Zorn compiled by GCC and by Clang. Every native
batch checks the count before warmup and after timing. The Go, Java, JavaScript,
TypeScript, Lua, Python and Ruby drivers check every invocation.

### GraalVM JIT and Native Image

`graal_bench.py` compares zero-GC Zorn, OpenJDK HotSpot, GraalVM Community
JIT, and Native Image with Serial and G1. It runs the Sieve, Queens and Mandelbrot
kernels above using the matched Java adapter, the multilingual fixture from
`application_bench.py` through the shipped word-count algorithm, and the
three-byte HTTP/1.1 response from the loopback HTTP suite. The HTTP comparison
uses one client, one server worker, and a new connection per request.

```sh
bench/docker/run.sh test
bench/docker/run.sh --cpu 5 -- python3 -IB bench/cross-language/graal_bench.py /opt/awfy --cpu 5 > graal-run.json
```

The shared image provides GraalVM CE for the JIT and Serial Native Image, and
Oracle GraalVM for G1 Native Image. The two AOT variants use different GraalVM
editions. The [Native Image GC documentation](https://www.graalvm.org/jdk25/reference-manual/native-image/optimizations-and-performance/MemoryManagement/)
describes their collector availability. Outside the shared image, set
`GRAALVM_HOME` and `GRAALVM_G1_HOME` or pass `--graalvm` and `--g1-graalvm`.
Each installation is optional. An explicitly configured toolchain must build
and run successfully. OpenJDK supplies the shared Java class files.

Each round starts a fresh process for each mode and rotates execution order.
`cold_process_ns` measures wall time from launch through the first checked
output. HTTP also reports `cold_startup_ns` through the server-ready line. The
word-count worker opens the same tmpfs input and writes a full frequency table
on each request, with a fresh scanner or map each time. This measures file I/O
with page cache and includes the local pipe transfer. HTTP measures each
request through receipt of its body and checks status, version, content length,
connection closure, body bytes, and server counters. The kernel adapters
check each invocation against the shared numerical oracle.

The report includes the warmup curve where timed and all individual samples
after the fixed warmup budget. `warmup_stable` compares the last three 50-call
window medians, with a 10% tolerance. It is a heuristic for interpreting JIT
results and is null when fewer than 150 warmup calls were recorded. Zorn
kernel warmup runs without per-call timing. Process peak RSS covers the
complete run, including startup, warmup, and runtime overhead. The report
records exact SDK versions, JVM and Native Image flags, build time, builder
peak RSS, and executable size for the image containing all five workloads.

`native_image_over_zorn` divides the same-workload Native Image medians
by the Zorn medians for startup latency, peak RSS, and warm invocation or
request latency. Ratios above one indicate higher time or memory use for
Native Image. Each ratio reflects the recorded collector, workload, and CPU.

### OpenJDK HotSpot warmup in the main runner

Each Java sample is a fresh JVM. The report keeps three views separate in each workload's `java` object:

- `cold_process_ns`: parent wall time from launching the RSS helper through the first validated invocation and its output. It includes the helper, JVM startup, class loading and the output handshake; `first_ns` is that invocation alone.
- Each run's `warmup_ns`: individual invocation times, starting with the cold invocation. After at least 150 calls, three consecutive 50-call window medians within 10% mark the run stable. The cap is 1,000 calls by default; `warmup_stable: false` means the cap was reached, not that steady state was proven. Stability is only a heuristic: later recompilation remains possible.
- `warm_ns`: median, nearest-rank p95, min and max of all individually timed warm invocations across JVMs. Each run also retains its raw `steady_ns`. The ordinary `median_ns` uses the median of each JVM's warm-invocation median, for comparison with the other process samples. Do not treat warm measurements from an unstable run as proven steady state.

For shorter exploratory runs, for example:

```sh
bench/docker/run.sh --cpu 5 -- python3 -IB bench/cross-language/run.py /opt/awfy --java-warmup 200 --java-samples 20 > run.json
```

Run the focused adapter tests against that checkout and JDK:

```sh
bench/docker/run.sh -- python3 -IB -m unittest discover -s bench/cross-language -p test_java.py
```

Each invocation is checked against the shared numerical oracle and its result is written to a volatile sink; sizes enter at runtime. Upstream Sieve, Queens and Permute hard-code 5,000, eight and six respectively; the adapter rejects other sizes for those upstream classes. The original Mandelbrot numeric method is private, so a typed method handle calls it directly, without changing its source or replacing its checksum with a boolean. Java's matched Sieve returns a primitive; matched Queens also observes the completed board; matched Mandelbrot uses the same arithmetic as the native ports; matched Permute checks its restored array. Java arrays remain heap objects, not native inline arrays.

The report records `java`/`javac` versions, requested flags, actual JVM input arguments, VM version, effective tiered compilation settings, GC names, per-process peak RSS in KiB and GC logs/pause counts. The RSS helper measures the JVM without inheriting the Python coordinator's memory high-water mark. Collection counts/time and current-thread allocated bytes cover warmup after the first invocation plus warm samples, including measurement-harness allocations; unavailable counters are `null`. Allocated bytes are not a count of allocated objects. `-Xlog:gc` covers the whole JVM including startup. Individual-call timers, the volatile sink, validation and telemetry add overhead; unlike the native batch timers, they are not subtracted.

### JavaScript and TypeScript

The main runner includes Node.js and, when available, Bun and Deno. Each runs both the checked-in TypeScript adapter directly and the JavaScript emitted from the same source by `tsc`, for upstream and matched kernels. Node must support native type stripping; the shared image supplies all three runtimes and TypeScript. Type annotations are erased, so the two variants measure the same algorithms, including any runtime startup or type-stripping cost; they are not separate language implementations. Bun uses JavaScriptCore, while Node and Deno use V8.

Each sample launches a separate, untimed oracle preflight, then a fresh measured process. `cold_process_ns` runs from launching the RSS helper through the first checked result and its output; `first_ns` isolates that invocation. `warmup_ns` records every invocation, starting with the first. The same three 50-invocation window heuristic as Java reports `warmup_stable`; hitting `--script-warmup` without it does not prove steady state. `steady_ns` contains every individually timed warm invocation, with `warm_ns` summarizing them across processes. A check immediately precedes the warm batch, every timed result is checked, and a final untimed result is checked afterward. The separate preflight leaves the measured process's JIT cold but may warm OS file caches. All variants participate in the same balanced, CPU-pinned rotation as the other languages.

The report records `node -v`, Node's V8 version, available Bun/Deno versions, the TypeScript compiler and its flags, each launch command and runtime input arguments, runtime-reported versions, `NODE_OPTIONS`, and per-process peak RSS in KiB. RSS includes the runtime and harness. The adapter passes the workload size at runtime and folds observed results into a published checksum sink. Its upstream Sieve calls the original `sieve` method with runtime-sized flags; upstream Queens fixes its size at eight and its adapter observes and checks all ten written boards. The matched Queens also checks its boards. Upstream Permute fixes its size at six; the adapter checks that its array is still zero-filled after each run and that the matched array is restored. Tests exercise alternate sizes in the same warmed process, verify the Node optimized Sieve path, and reject incorrect checksums and boards. These checks establish observable data dependencies, not a proof about every optimization made by a JIT. Validation, checksum work, individual timers and the board checks add overhead, especially to Queens; compare results as measured rather than attributing all time to the kernel alone.

For a shorter exploratory comparison on one workload, use enough rounds for the complete balanced rotation (the runner reports the required multiple if `--rounds` is invalid):

```sh
bench/docker/run.sh --cpu 5 -- python3 -IB bench/cross-language/run.py /opt/awfy --workload sieve --java-warmup 10 --java-samples 2 --script-warmup 10 --script-samples 2 --dynamic-warmup 10 --dynamic-samples 2 > run.json
```

### Lua, Python, and Ruby

The main runner benchmarks LuaJIT, PUC-Rio Lua (`lua -E`), CPython (`python3 -IB`), PyPy (`pypy3 -IB`, when installed), and Ruby with (`ruby --yjit`) and without (`ruby --disable-yjit`) YJIT. The shared benchmark image supplies all six configurations. Single-size runs execute the unmodified `benchmarks/Lua/`, `benchmarks/Python/`, and `benchmarks/Ruby/` modules at the pinned AWFY commit. The runner checks the source directories for local changes. Sweeps pass runtime sizes to the upstream Sieve, Mandelbrot and Permute kernels and use size-aware Queens solvers. CPython and PyPy use `bytearray` flags for Sieve sweeps.

Each sample runs an untimed `--verify-only` preflight process and then a fresh measured process wrapped by `storage_rss`. The launcher strips interpreter environment overrides. LuaJIT times invocations via FFI `clock_gettime(CLOCK_MONOTONIC)`, PUC-Rio Lua via the compiled C17 `lua_clock.c` monotonic extension, Python/PyPy via `time.perf_counter_ns()`, and Ruby via `Process.clock_gettime(Process::CLOCK_MONOTONIC, :nanosecond)`. Every invocation checks the oracle and updates a shared 32-bit checksum sink. The adapters also validate solved Queens boards and restored Permute arrays.

Each workload's `dynamic` object includes these fields.
- `cold_process_ns` (wall time from process launch through the first validated result) and `cold_first_ns` (that first invocation alone)
- `warmup_ns` and `warmup_run_median_ns` (warmup curve using the same three 50-call window 10% stability heuristic as Java and JS/TS)
- `warm_ns` and `warm_run_median_ns` (warm steady-state invocations and per-process medians; `median_ns` uses the median of per-process warm medians)
- `peak_rss_kib` (child high-water mark from `wait4`), `version`, `flags`, `command`, `stable_runs`, and per-run adapter-reported JIT state

By default, the JIT configurations allow up to 1,000 warmup calls and 100 warm samples on Sieve, Queens and Permute, and 200 / 20 on Mandelbrot. Interpreter budgets are 32 / 32 and 4 / 8 respectively. `--dynamic-warmup` and `--dynamic-samples` set those budgets before sweep scaling. The focused adapter suite runs with the following command.

```sh
bench/docker/run.sh -- python3 -IB -m unittest discover -s bench/cross-language -p test_dynamic.py
```

### Storage allocation and teardown

`storage_bench.py` compares the depth-7, four-way AWFY Storage tree on Zorn, upstream C++, Rust, Go, upstream Java, upstream JavaScript on Node, and upstream Python. It uses AWFY's seed 74755 and `(seed * 1309 + 13849) & 65535`; the 4,096 leaves contain 22,420 slots in total. Every implementation checks the 5,461-node result before and after each timed batch. The Zorn, Rust, Go, Node and Python runners also check the final random seed.

```sh
bench/docker/run.sh --cpu 5 -- python3 -IB bench/cross-language/storage_bench.py /opt/awfy > storage-run.json
```

In addition to the prerequisites above, this runner requires Go, Node.js, and both `java` and `javac`. It builds before timing, pins each process to the selected CPU, rotates the language order, and reports raw individual invocation times, median, nearest-rank p95/p99, p99-minus-median jitter, and per-process peak RSS (`ru_maxrss`, KiB). `--rounds`, `--samples` and `--warmup` adjust the run; use enough invocations for tail percentiles. RSS includes each language runtime and the measurement harness, not only the tree. Java records its existing GC telemetry and warmup-stability heuristic; its warmup cap includes the first invocation.
Each sample is forked by a small native launcher before `wait4`, so the child's RSS high-water mark does not inherit the Python coordinator's resident memory. The launcher is outside the invocation timers; Java's cold-process number includes the launcher.

The Zorn tree is rooted in state and uses one arena for nodes and a sequence of owned sequences for leaf storage. A **fresh domain** is created and initialized for each invocation, and destroyed inside the timer after reading the checksum. This also times domain/state creation, initialization, invariant checks and guarded dispatch. The upstream C++ tree is released with `delete[]`, Rust drops owned vectors, and Python's reference counting releases the tree before the call returns. Java, Go and Node leave reclamation to their runtimes; a timed invocation need not include a collection. Layouts and allocation counts differ: in particular, Zorn sequences grow to at least 16 slots, and its arena batches nodes. The results compare these implementations, not identical allocation layouts or isolated GC pause times.

Node and Python invoke the upstream tree builder directly to retain the root until construction completes and check the RNG. Java uses the unmodified upstream benchmark and may be optimized by the JVM. The Go and Rust ports retain their trees until the end of each invocation. Cross-runtime timer and validation overhead are included; do not infer a universal language ratio from this microkernel.

### Json recursive-descent parsing

`json_bench.py` compares parsers that construct a complete JSON value tree from
AWFY's 25,820-byte RAP fixture. The pinned checkout supplies the unmodified C++,
Java, JavaScript and Python parsers. AWFY has no Rust or Go version of this
workload, so those two are local recursive-descent ports. The runner checks the
fixture digest and equality across the upstream sources; the C++ and Java
drivers also compare their embedded fixture with the bytes supplied to the
ports. Every invocation verifies the root object, `head`, the 156-element
`operations` array, the request counter and the first operation's structure.
The Zorn, Rust, Go, Node.js and Python drivers also check its text. The Zorn
port stores values in an `Arena<Node>` with typed payload variants, owned
`String` values, and sequences of array elements and object members. Member
order and duplicate names are retained; lookup selects the last matching name.
Like the pinned AWFY parser, it accepts simple string escapes and does not
implement `\u` escapes. The test suite also inspects a nested tree containing
booleans, null, empty containers, UTF-8, escapes and an exponent, and checks
malformed inputs.

```sh
bench/docker/run.sh test
bench/docker/run.sh --cpu 5 -- python3 -IB bench/cross-language/json_bench.py /opt/awfy --cpu 5 > json-run.json
```

Each process performs an untimed validation, warmup and individually timed
invocations. The default 14 rounds rotate all seven languages forward and
backward. The report retains individual samples, median and tail latency,
MiB/s calculated from the median, and child-process peak RSS in KiB. RSS is a
process high-water mark including the runtime and harness, not just the tree.
The default warmup is short; JVM and V8 compilation or later collection may
still affect the samples. Increase `--warmup`, `--samples`, and `--rounds` for
longer studies.

Timed work includes validation. For Zorn it also includes copying the
fixture into an owned string, creating and destroying a fresh allocation domain,
initialization and guarded dispatch. C++ copies the fixture in its parser and
deletes the tree in the timed call; Rust drops its tree before returning and
Python's reference counting normally releases it there. Java, Go and Node.js
may collect later. These differences, the ports' distinct layouts and validation
accessors, and runtime startup retained in RSS limit direct attribution of a
ratio to parsing alone. The checked-in Zorn fixture is split into bounded
string literals and checked against the pinned upstream input before building;
it is not read from disk inside a measured invocation.

A recorded run on 7 December 2026 pinned CPU 1 of an Intel Core Ultra 7 255H
in the shared container. AC was online, the governor was `powersave` and the
energy preference was `performance`. Fourteen balanced rounds used ten warmups
and ten timed invocations per process. Latency is the median of 140 samples;
RSS is the largest process high-water mark across the 14 runs. See the
[raw measurements](json-reference-run.json) for conditions, source hashes and
individual samples. The core was pinned, not isolated from other workloads.

| Implementation | Median latency (ms) | MiB/s | Maximum process RSS (MiB) |
|---|---:|---:|---:|
| Zorn (fresh domain) | 9.634 | 2.56 | 16.08 |
| C++ (upstream) | 0.277 | 88.82 | 4.45 |
| Rust | 0.128 | 193.00 | 2.63 |
| Go | 0.266 | 92.49 | 7.96 |
| Java (upstream) | 2.971 | 8.29 | 65.29 |
| Node.js (upstream) | 0.501 | 49.16 | 59.11 |
| Python (upstream) | 5.292 | 4.65 | 24.35 |

### Word count and loopback HTTP

`application_bench.py` compares the Go ports with the shipped Zorn examples. It uses the same small UTF-8 input and sorted count output as [the Linux application benchmarks](../LINUX-APPLICATIONS.md). This is a startup and functional check; use the [multi-megabyte file benchmark](word_count/README.md) for throughput. The word-count port uses 4 KiB input buffering, UTF-8 decoding, FNV-1a hashing with linear probing, and heapsort. It compares all output bytes on every invocation. Zorn timings include each run-once process launch. Go reports a fresh process through its first verified result, then in-process timings using the same input bytes.

The HTTP port runs the same incremental state machine with an 8 KiB request buffer. Two Go workers use TCP on an ephemeral IPv4 loopback port and close each connection after one response. Both servers run the same two-client workload, with eight requests per client per batch and byte validation on every response. Request latency includes connection and response transfer through EOF. The cold measurement ends when the parent receives the listening port.

```sh
bench/docker/run.sh --cpu 5 -- python3 -IB bench/cross-language/application_bench.py > applications-run.json
```

### Go measurements

The kernel, Storage, Towers, NBody and application runners build the same pure-Go executable with `go build` and standard bounds checks. Their reports record the Go version, `GOARCH`, flags, wall time for the build command using the container's Go cache, and executable size in bytes. Builds and runs use the selected CPU. The kernel comparison gives Go the same batch and warmup sizes as the native ports and checks the numeric oracle on every invocation. Json and Richards use their own standalone Go drivers, described in their sections.

In the shared runners, each Go sample starts a new process. `cold_startup_ns` measures wall time from the RSS launcher through the Go program's first output at entry to `main`. `cold_process_ns` continues through the verified first result or HTTP listening port. For numeric kernels and word count, `first_ns` times only the first invocation and its validation. `peak_rss_kib` covers the child process through exit. MemStats deltas report allocated bytes, allocation count, completed GC cycles and total GC pause nanoseconds over warmup and timed samples, including harness allocations. The raw `GODEBUG=gctrace=1` lines cover the entire process. MemStats reads sit outside the invocation timers. GC tracing is enabled throughout, so its work can affect elapsed time.

### Towers linked piles and arena reclamation

`towers_bench.py` moves 13 disks between three linked piles and checks **8,191 moves on every invocation**. It follows AWFY's setup with sizes 0 through 13, where the size-13 disk remains on the source pile. The comparison uses the upstream C++ heap, Java, Node.js and Python kernels, a Go heap port, a Rust heap port, and three arena implementations in Zorn, C++ and Rust.

```sh
bench/docker/run.sh test
bench/docker/run.sh --cpu 5 -- python3 -IB bench/cross-language/towers_bench.py /opt/awfy --cpu 5 > towers-run.json
```

Each arena starts empty, grows to hold 14 nodes, and uses checked generational handles for the pile heads and disk links. The C++ and Rust slabs use separate slot and generation buffers, growing from 8 to 16 slots. All three arena kernels drain the final piles in order, free each disk, and check that zero live slots remain before the arena is destroyed. Timings include construction, moves, validation and explicit arena teardown. The managed runtimes schedule reclamation independently. The Zorn timer also includes guarded cell dispatch.

The runner builds all variants before timing, rotates the order across forward and reverse rounds, and records individual invocation latencies and process peak RSS. The default 18 rounds cover both rotations for all nine variants. Java uses the same warmup heuristic and telemetry as Storage.

### Bounce

`bounce_bench.py` advances 100 balls for 50 ticks. Each invocation starts the
upstream JenkinsRandom LCG at seed 74755 and advances it with
`(seed * 1309 + 13849) & 65535`. A ball that crosses both walls on the same
tick counts once. The runner validates **1,331 bounces** before steady-state
timing and after every one-invocation timed sample.

The comparison uses pinned upstream C++, Java, JavaScript on Node.js and Python,
plus Zorn, Rust, matched C++ and a Go port. Zorn uses a local fixed array
of signed 32-bit ball records and the standard checked build, including array
bounds checks, checked arithmetic and safepoints. The matched C++, Rust and Go
ports use the same fixed-array layout. Timings include ball initialization and
all 50 ticks. Zorn timings also include guarded dispatch.

```sh
bench/docker/run.sh --cpu 5 -- python3 -IB bench/cross-language/bounce_bench.py /opt/awfy --cpu 5
```

### NBody

`nbody_bench.py` compares the AWFY symplectic integrator for the Sun, Jupiter,
Saturn, Uranus and Neptune at 1,000, 25,000 and 250,000 steps. Each batch builds
a fresh system, balances its initial momentum, advances it with a fixed step
of 0.01 and reads its total kinetic and potential energy. The step count enters
Zorn and the native references through the benchmark host's runtime state.
The Go, Java, Node.js and Python drivers take it from their command lines.

| Steps | Expected final energy |
|---:|---:|
| 1,000 | −0.169087605234606 |
| 25,000 | −0.16907126522770957 |
| 250,000 | −0.1690859889909308 |

The pinned upstream Python kernel supplies the first two oracles. AWFY
publishes the third. The drivers validate an untimed simulation before
measurement and validate every warmup and timed batch within an absolute
tolerance of `1e-12`. Timing includes system initialization, integration
and energy calculation. The Go timer also includes the oracle comparison.

The Zorn and C builds use GCC and Clang with `-ffp-contract=off`. Rust
uses ordinary binary64 operators, Zig uses strict float mode in both ReleaseSafe
and ReleaseFast, and Go uses explicit rounding at multiply-add boundaries.
Java, Node.js and Python run the pinned upstream arithmetic.

```sh
bench/docker/run.sh test
bench/docker/run.sh --cpu 5 -- python3 -IB bench/cross-language/nbody_bench.py /opt/awfy > nbody-run.json
```

The report includes raw times and latency summaries per step count, the run
order, both reported energies, and the toolchain versions. Each round starts
fresh processes. Use `--warmup`, `--samples` and `--rounds` to adjust the
measurement. JVM and V8 warmup depends on the selected counts.

### Richards scheduler

`richards_bench.py` runs the six-task Richards scheduler with its linked packet
queues, four handler kinds and priority-based task switching. At 1,000 idle
iterations the queue and hold counts are **2,322 and 928**. The pinned AWFY
sources instead use 10,000 iterations and produce **23,246 and 9,297**. The test
suite exercises both inputs across all seven implementations.

```sh
bench/docker/run.sh test
bench/docker/run.sh --cpu 5 --pmu -- python3 -IB bench/cross-language/richards_bench.py /opt/awfy --cpu 5 --branch-counters > richards-run.json
```

The runner copies the pinned upstream C++, Java, JavaScript and Python sources
to a temporary directory, changes the idle count, and returns both actual
counters instead of a boolean. It checks each edit against the expected source
text. No scheduler operation is replaced. Rust uses indexed vectors, Go uses
heap objects and interface dispatch, and Zorn uses task and packet arenas,
generational handles and an exhaustive payload-enum dispatch. Their layouts,
allocation strategies and safety checks differ. The native timer includes
guarded cell entry for Zorn and the upstream C++ allocation tracker;
managed runtimes control their own reclamation.

All implementations return `queue_count * 2^32 + hold_count`. The runner
checks the independently specified result before and after each batch, and
the Java, JavaScript and Python adapters also check every measured invocation.
It records per-invocation times, peak process RSS, versions, source digests and
balanced process order. The JVM reports its warmup-stability heuristic; a
run that has not stabilized is not proof of steady state. RSS includes the
runtime and measurement harness, not only scheduler allocations.

With `--branch-counters`, Linux hardware branch and branch-miss counts cover
the **whole user-mode process**, including startup, warmup, timers and its
threads; kernel and hypervisor events are excluded. Raw counts and each
event's enabled/running times are recorded. The per-invocation and miss-rate
estimates scale for multiplexing and include that overhead, so they are not
isolated kernel counters, especially for managed runtimes. Increase the
number of samples when startup dominates. The option fails if counters are
unavailable; run the container with `--pmu` where required. Omit the option for
the ordinary functional suite, which does not require hardware access.

The following measurement used CPU 5 of an Intel Core Ultra 7 255H on
7 December 2026, with AC power and the `performance` energy preference. It used
14 balanced rounds of 100 timed calls per implementation, 150 warmup calls
outside Java, and a Java warmup cap of 1,000. The JVM stability heuristic passed
in all 14 rounds. Both hardware counters ran for their full enabled time. The
test suite was pinned separately to CPU 0 during this run. The complete sample,
source digests and tool versions are in [the recorded run](richards-reference-run.json).

| Implementation | Median time (µs) | Estimated process branch misses per call | Median peak RSS (MiB) |
|---|---:|---:|---:|
| Zorn (arena) | 361.89 | 607 | 2.93 |
| C++ (upstream) | 71.29 | 859 | 4.57 |
| Rust | 62.86 | 486 | 4.80 |
| Go | 66.91 | 750 | 3.19 |
| Java (upstream) | 74.55 | 12,780 | 50.23 |
| Node.js (upstream) | 112.55 | 7,066 | 54.96 |
| Python (upstream) | 3,995.89 | 19,518 | 24.23 |

The branch estimates include process startup and runtime activity and should not
be interpreted as counts from the scheduler alone. Peak RSS includes each
runtime and its harness. The table describes this machine and run only.

### Havlak loop recognition

`havlak_bench.py` runs AWFY's Havlak macro-benchmark over a synthetic
control-flow graph of 5,213 basic blocks. Havlak's loop-recognition algorithm
extends Tarjan's union-find loop analysis to irreducible loops. One invocation
is `LoopTesterApp().main(1500, 50, 10, 10, 5)`, the body of AWFY's
`innerBenchmarkLoop`. It does three things:

1. Recognizes the loops of an 11-block CFG 1,500 times.
2. Grows the graph to 5,213 blocks: ten parallel loop trees of ten loops, each
   containing five base loops.
3. Runs 51 complete loop-recognition passes over the grown graph.

Every implementation checks the loop and node counts on every invocation
against the upstream oracle. `--inner` selects 1, 15, 150, 1500 or 15000; the
AWFY default, 1500, gives **6,102 loops and 5,213 nodes**. The 51 passes over
the large graph dominate the work, so `--inner 1` costs nearly as much as 1500.

```sh
bench/docker/run.sh test
bench/docker/run.sh --cpu 5 -- python3 -IB bench/cross-language/havlak_bench.py /opt/awfy --cpu 5 > havlak-run.json
```

The test suite checks:
- all seven implementations against the oracle at 1, 15, 150 and 15,000 inner
  iterations,
- that every driver and profile rejects inner values without an oracle and
  malformed counts,
- that the runner rejects results breaking the reporting contract,
- a complete short report, including every allocation counter and profile.

The C++, Java, JavaScript and Python implementations are the unmodified pinned
upstream sources. Their adapters call `LoopTesterApp().main` directly. The
Node.js adapter compiles the upstream module with one appended export instead
of copying it. AWFY has no Rust or Go version, so those are local ports of the
Java sources.

All ports keep the upstream graph and algorithm:
- a CFG of basic blocks with in-edge and out-edge vectors and an edge list,
- DFS numbering through a chained identity dictionary with AWFY's hash, resize
  and bucket-split rules,
- union-find nodes with AWFY's path compression, which sets collected nodes to
  the start node's parent,
- vector-backed sets with linear membership tests,
- a work list with constant-time `removeFirst`,
- a loop structure graph with nesting levels.

Every pass builds a fresh finder with its own vectors, dictionary and
union-find nodes, as upstream does. Representations differ by language:
- Zorn stores blocks and loops in `Seq`s and refers to them by index. Each
  finder allocates its union-find nodes and dictionary entries in an `Arena`,
  linked by generational `Handle`s. The standard library's map
  (`stdlib/textmap`) is keyed by `String`, so the port implements the AWFY
  identity dictionary itself, with a `Seq` of bucket heads over the entry
  arena.
- Rust uses the same index-based layout over `Vec`s.
- Go transliterates the Java pointer graph.

One timed invocation constructs the app and runs `main`. Zorn, C++ and
Rust also destroy the app inside the timer: the Zorn step's local is
destroyed before the step returns, and upstream C++ destroys its temporary
within `inner_benchmark_loop`. Java, Go, Node.js and Python reclaim the graph
when their collectors run, which can be during a later invocation. For
Zorn, the timer also includes guarded cell entry. Each process runs
warmup invocations before its timed samples. By default there are 14 rounds,
which rotate all seven implementations forward and backward, with five warmups
and five timed invocations per process and two profiled invocations per
allocation profile. `--rounds`, `--warmup`, `--samples` and `--profile-samples`
change these. Every timed process runs under a
small launcher, `havlak_rusage`, which reports the process's peak RSS, user and
system CPU time, and page faults from `wait4`.

#### Allocation accounting

Every implementation reports allocation churn per timed invocation, but the
counters measure different things. The report labels each scope:

| Implementation | Counted inside each timed invocation | Separate untimed profile |
|---|---|---|
| Zorn | Allocation-domain calls (`alloc`, `realloc`, `free`) the runtime made for the cell; the bytes they requested; the `mmap`/`munmap` calls behind them; peaks of live domain bytes and mapped bytes. Counted by link-time wrappers in the Zorn host | — |
| C++ | Calls to every replaced global `operator new`/`new[]` and `delete`/`delete[]`, and the bytes requested | — |
| Rust | Global allocator `alloc`/`alloc_zeroed`, `realloc` and `dealloc` calls, and the bytes requested | — |
| Go | `runtime.MemStats` deltas: `Mallocs`, `Frees`, `TotalAlloc`, GC cycles and pause time, including runtime-internal allocations | — |
| Java | Bytes allocated by the workload thread (`ThreadMXBean`), and JVM-wide collector count and time | JFR `jdk.ObjectAllocationOutsideTLAB` events on the workload thread with `-XX:-UseTLAB`, so that every heap allocation is an event; objects removed by escape analysis do not allocate |
| Node.js | Delta of V8's `total_allocated_bytes` | V8 heap-profiler allocation tracking: objects and bytes allocated inside the invocation, including objects collected before the snapshot. The profile uses `--disable-optimizing-compilers` to avoid a V8 allocation-tracker crash during deoptimization; the baseline compiler remains enabled, so its counts can differ from the normally optimized timed process |
| Python | Cyclic garbage collector runs | CPython RAW, MEM and OBJ allocator calls, reported separately; nested calls can appear in more than one domain, so they must not be added |

The profiles run after the timed rounds, with the same warmup, in separate
processes. Their instrumentation therefore does not affect reported latency or
RSS. Running without TLABs and under allocation tracking can change allocation
behaviour. The counts describe those configurations, not identical allocators.
The JVM's escape analysis removes more allocations once C2 has compiled the hot
methods, so Java's counts settle only after a few invocations; the default
warmup is five. The native counters stay enabled during timing; their cost is
an increment per call.

#### Recorded run

[The recorded run](havlak-reference-run.json) used CPU 5 of an Intel Core Ultra
7 255H on 7 December 2026, in the shared container. Settings:
- 1,500 inner iterations,
- 14 balanced rounds of five warmups and five timed invocations per process,
  so 70 samples per implementation,
- two profiled invocations per allocation profile.

AC power was online, the governor was `powersave` and the energy preference was
`performance`. Other agents' builds and benchmarks shared the host: the
one-minute load average was 9.4 just before the run and 12.5 three minutes in.
Two other container runs overlapped it: the full test suite on CPU 2 during
the run's first 12 minutes, and the Havlak tests on CPU 3 for about two
minutes. The core was pinned, not isolated, so treat the ratios as indicative
of this machine and run only.

| Implementation | Median latency (ms) | p95 latency (ms) | Median peak RSS (MiB) | Kernel share of process CPU time |
|---|---:|---:|---:|---:|
| Zorn | 3,061.0 | 4,955.8 | 112.7 | 85% |
| C++ (upstream) | 77.4 | 114.5 | 8.6 | 8% |
| Rust | 45.1 | 69.4 | 6.4 | 1% |
| Go | 209.9 | 295.2 | 34.9 | 4% |
| Java (upstream) | 88.0 | 176.9 | 503.8 | 11% |
| Node.js (upstream) | 126.8 | 172.3 | 169.0 | 5% |
| Python (upstream) | 3,377.0 | 5,696.6 | 46.2 | 1% |

Allocation churn per invocation, as medians; the scopes are those in the
accounting table above:

| Implementation | Allocations | Allocated MiB |
|---|---|---:|
| Zorn | 701,111 domain `alloc`/`realloc` calls, behind 697,886 `mmap` calls | 258.3 requested |
| C++ (upstream) | 2,628,188 `operator new` calls | 274.4 requested |
| Rust | 710,078 `alloc`/`realloc` calls | 137.8 requested |
| Go | 2,608,210 mallocs | 151.9 |
| Java (upstream) | 4,814,103 objects (JFR profile) | 144.2 (workload thread) |
| Node.js (upstream) | 7,349,308 objects (heap profile) | 469.4 (V8 heap) |
| Python (upstream) | 11,650,630 OBJ, 1,484,071 MEM and 2,319 RAW allocator calls (profile) | not measured |

Zorn took about 40 times as long as C++ and slightly less than CPython.
Most of its time goes to the allocation domain, not to the algorithm: the
process spent 85% of its CPU time in the kernel.

The reason is the domain allocator. `runtime/src/domain.c` gives every block
its own mapping, rounded up to whole 4 KiB pages. Each `Seq` buffer and each
arena buffer therefore costs:
- an `mmap` when it is allocated, and another `mmap` and `munmap` whenever it
  outgrows its mapping,
- a page fault on first touch, about 730,000 minor faults per invocation,
- a `munmap` when it is freed.

Only about 3,200 of the 701,111 domain calls were served inside an existing
mapping.

The port keeps upstream's allocation pattern. Each of the 51 passes over the
large graph builds fresh per-block predecessor vectors, node pools, work lists
and path-compression lists. One invocation therefore creates and destroys about
700,000 buffers. Rust makes about as many allocation calls through the system
allocator, and its whole invocation takes 45 ms.

Live domain data peaks at 6.3 MiB, while mapped domain memory peaks at
110.9 MiB, because every small sequence occupies at least one 4 KiB page. That
page rounding sets Zorn's peak RSS. Even Zorn's user time, about
0.46 s per invocation (process user time divided by its ten invocations), is
more than six times C++'s 0.07 s.

A finder that reused its storage across passes would avoid most of these
mappings. Upstream allocates a fresh finder for every pass, and the benchmark
keeps that pattern.

Representations differ between ports. The local Rust port, which is
index-based, made about a quarter of upstream C++'s allocation calls. Compare
the Rust and Go ports with the upstream implementations with that in mind.

Java's peak RSS reflects the JVM's default heap sizing under this allocation
rate; one collection ran per invocation. The 95th percentiles show the shared
host's noise.

### DeltaBlue incremental constraint solver

`deltablue_bench.py` compares the full AWFY DeltaBlue constraint solver
(`chainTest` and `projectionTest`, covering `Stay`, `Edit`, `Equality`, and
`Scale` constraints, strength propagation, incremental add/remove, and plan
extraction/execution) across Zorn, upstream C++, Rust, Go, upstream Java,
upstream Node.js, and upstream Python at problem sizes **100**, **500**, and
**1,000**.

```sh
bench/docker/run.sh test
bench/docker/run.sh --cpu 5 -- python3 -IB bench/cross-language/deltablue_bench.py /opt/awfy --cpu 5 > deltablue-run.json
```

All seven implementations preserve the full constraint graph, all eight strength
levels, incremental satisfaction/retraction, stay optimization, and polymorphic
constraint execution:
- **Zorn (`deltablue.zorn`)** stores variables and constraints in typed
  `Arena<Variable>` and `Arena<Constraint>` pools linked by generational
  `Handle<T>`, represents variable adjacency lists, plans, and solver worklists
  with `Seq<T>`, and dispatches `Stay`, `Edit`, `Equality`, and `Scale`
  constraints via an exhaustive `ConstraintKind` payload enum.
- **C++**, **Java**, **Node.js**, and **Python** copy the pinned upstream AWFY
  sources to a temporary directory with verified edits that return the exact
  packed checksum instead of a boolean without altering solver logic.
- **Rust (`deltablue.rs`)** uses indexed vectors and a payload enum; **Go
  (`deltablue.go`)** uses heap structs and interface dispatch.

Every invocation returns `(chain_checksum << 32) | projection_checksum`, where
`chain_checksum = 4950 + (n + 1)` (the sum of `vars[n].value` across all 100
plan executions plus `plan.size()`) and
`projection_checksum = 1175 + (5 * n + 3000) * (n - 1)` (the sum of verified
values across all four projection checks), while retaining every upstream
assertion:

| Size (`n`) | `chainTest` oracle | `projectionTest` oracle | Packed `u64` oracle |
|---:|---:|---:|---:|
| 100 | 5,051 | 347,675 | 21,693,880,159,771 |
| 500 | 5,451 | 2,745,675 | 23,411,869,476,171 |
| 1,000 | 5,951 | 7,993,175 | 25,559,358,371,671 |

A verification run on 7 December 2026 used CPU 5 of an Intel Core Ultra 7 255H
(AC power, `powersave` governor, `performance` energy preference, 3 balanced
rounds of 10 timed calls after 10 warmup calls, and a Java warmup cap of 300;
JVM stability passed in 3/3 rounds at `n = 100`, 1/3 at `n = 500`, and 0/3 at
`n = 1000`, so the larger Java numbers include JIT variation):

| Implementation | `n = 100` median (ms) | `n = 500` median (ms) | `n = 1000` median (ms) | `n = 1000` peak RSS (MiB) |
|---|---:|---:|---:|---:|
| Zorn (arena) | 1.902 | 9.376 | 18.978 | 10.62 |
| C++ (upstream) | 0.071 | 0.409 | 0.831 | 4.86 |
| Rust | 0.048 | 0.257 | 0.568 | 5.08 |
| Go | 0.081 | 0.332 | 0.819 | 8.11 |
| Java (upstream) | 0.142 | 0.459 | 0.541 | 162.77 |
| Node.js (upstream) | 0.162 | 1.082 | 2.895 | 75.76 |
| Python (upstream) | 2.553 | 12.992 | 28.232 | 34.94 |

Each variable's `Seq<Handle<Constraint>>` and each transient worklist `Seq` in
Zorn currently allocates a page-aligned block in the runtime's allocation
domain (`zorn_domain`), which accounts for both the linear latency overhead and
the ~10.6 MiB peak RSS at `n = 1,000`. Peak RSS includes each runtime and its
measurement harness.

### CD collision detection

`cd_bench.py` runs the AWFY CD aircraft collision detector. A simulator moves
pairs of aircraft for 200 frames. The detector keeps each aircraft's last
position in a red-black tree keyed by call sign and draws every motion onto a
2D voxel grid, which is kept in a second red-black tree. A fresh red-black tree
per motion records the voxels already visited. Each pair of motions that share
a voxel is tested for a close approach during the frame. One measured
invocation is AWFY's inner benchmark loop: create the simulator and the
detector, run the 200 frames and verify the total number of collisions.

| Aircraft | Verified collisions |
|---:|---:|
| 100 | 4,305 |
| 250 | 10,830 |
| 500 | 14,484 |
| 1,000 | 14,484 |

The runner measures 100 and 250 aircraft by default. `--aircraft` selects
any count with an AWFY oracle: 2, 10, 100, 200, 250, 500 or 1,000. The test
suite runs all seven implementations at the four sizes in the table.

```sh
bench/docker/run.sh test
bench/docker/run.sh --cpu 5 -- python3 -IB bench/cross-language/cd_bench.py /opt/awfy --cpu 5 > cd-run.json
```

The C++, Java, JavaScript and Python adapters call the pinned upstream
detectors and expose their numeric counts. C++ makes `CD::benchmark` public in
a temporary copy of `cd.h`. Java calls the private `benchmark(int)` through a
method handle. Node.js and Python call `cd(n)` and `CD._benchmark(n)`. Every
adapter verifies the count on each invocation, and the runner checks the
first and last counts from each process.

The Rust and Go ports in this repository follow AWFY's C++ and Java code.
Rust keeps the tree nodes in vectors linked by index, and Go uses one generic
pointer tree. Zorn has no generic functions, so `cd.zorn` writes the tree
once for call-sign keys and once for voxel keys. Its nodes are arena slots
linked by generational handles. Frames, motions and per-voxel motion lists are
sequences. Each implementation creates the trees and lists where upstream does,
but allocation granularity differs. The benchmark never removes an aircraft,
so `test_cd.py` also drives both Zorn trees through random insertions and
removals against a reference table and checks the red-black invariants after
every operation.

The Zorn implementation uses its platform's square root and ports the
sine and cosine needed for the simulation from fdlibm 5.3. The test compares
these functions with `java.lang.StrictMath` at the 200 frame times and around
the argument-reduction thresholds. The comparison implementations use their
language or platform math libraries. Each implementation must match the same
integer collision totals.

Each process runs one untimed, verified invocation, then `--warmup` untimed
invocations (default 10) and `--samples` individually timed invocations
(default 10). The default 14 rounds rotate the order forward and in reverse
for each aircraft count. The JVM and V8 use the same counts without a stability
check. Peak RSS covers the whole process, including each runtime and the
harness, and comes from the launcher that Richards also uses. The Zorn
timer includes guarded cell entry. The report also records the host's load
averages before and after timing.

Zorn uses its standard allocation domain for temporary arenas and
sequences. Each allocated buffer occupies at least one page in an anonymous
mapping. The per-motion trees and per-voxel lists exercise this allocation
path repeatedly.


The reference run pinned CPU 5 of an Intel Core Ultra 7 255H on 7 December
2026. Each implementation ran in seven fresh processes per size. Each process
verified one invocation, warmed up twice and timed three invocations. The
table reports median wall time in milliseconds over the 21 invocations and
median process peak RSS in MiB over the seven processes. The host was shared
during the run. Its one-minute load average rose from 20.5 to 47.7.
[Raw measurements](cd-reference-run.json)

| Implementation | 100 aircraft (ms) | 100 aircraft (MiB) | 250 aircraft (ms) | 250 aircraft (MiB) |
|---|---:|---:|---:|---:|
| Zorn (arena) | 598.91 | 4.07 | 1,784.14 | 5.69 |
| C++ (upstream) | 25.04 | 4.74 | 79.43 | 4.83 |
| Rust | 23.90 | 5.07 | 83.82 | 5.11 |
| Go | 33.68 | 7.95 | 133.64 | 8.27 |
| Java (upstream) | 60.47 | 110.91 | 83.81 | 157.23 |
| Node.js (upstream) | 47.67 | 71.91 | 160.56 | 88.20 |
| Python (upstream) | 1,536.28 | 28.66 | 4,967.86 | 30.88 |

The Zorn runs took 23.9× and 22.5× as long as upstream C++ at 100 and
250 aircraft, respectively. Their median peak RSS was 4.07 and 5.69 MiB.

## Benchmarks Game: fannkuch-redux and spectral-norm

`benchgame_bench.py` compares single-threaded scalar implementations of
[fannkuch-redux](https://benchmarksgame-team.pages.debian.net/benchmarksgame/description/fannkuchredux.html)
and [spectral-norm](https://benchmarksgame-team.pages.debian.net/benchmarksgame/description/spectralnorm.html).
It builds Zorn with GCC and Clang, C with each compiler, a matched C++
baseline compiled from the same C-compatible source with G++, Rust, Zig in
ReleaseSafe and ReleaseFast, Go, HotSpot Java, Node.js, LuaJIT and CPython in
the same container. The kernels take their size from runtime input; the host
sets the Zorn cell's state field before its first invocation.

| Workload | N | Exact result |
|---|---:|---|
| fannkuch-redux | 10 | checksum 73,196; maximum flips 38 |
| fannkuch-redux | 11 | checksum 556,355; maximum flips 51 |
| fannkuch-redux | 12 | checksum 3,968,050; maximum flips 65 |
| spectral-norm | 500 | 1.274224116 |
| spectral-norm | 2,000 | 1.274224152 |
| spectral-norm | 5,500 | 1.274224153 |

Fannkuch's harness result encodes both answers as `(checksum + 1) * 128 + max_flips`;
the bias preserves the negative checksum for N=2. Spectral-norm's result is the
positive norm rounded to nine decimal places and scaled by one billion. These
integers are exact in the host's numeric oracle.
Each validation, warmup and timed invocation must match its size's complete
oracle. Spectral-norm uses ten power iterations; native floating-point builds
disable contraction, and Zig uses strict float mode in both optimization modes.

```sh
bench/docker/run.sh test
bench/docker/run.sh --cpu 5 -- python3 -IB bench/cross-language/benchgame_bench.py --cpu 5 > benchgame.json
```

Choose a CPU from the available affinity mask. Use `--workload fannkuch` or
`--workload spectral` to run one workload. The complete comparison includes
large scalar Python cases and can take a long time. The default is one timed
invocation per implementation and size with no warmup; `--rounds`, `--warmup`
and `--samples` increase those counts. The native host additionally runs one
untimed validation invocation. Managed runtime startup and compilation are
outside each kernel timer, but a default sample may still include JIT activity;
it should not be interpreted as a proven steady-state measurement. The JSON
records source digests, compiler flags, versions, execution order, raw timings,
and CPU conditions. Run without other work on the selected CPU for timing data.

## Fairness and anti-cheating controls

Run the automated auditor in the shared benchmark image on a single CPU.

```sh
bench/docker/run.sh --cpu 5 -- python3 -IB bench/cross-language/audit.py /opt/awfy --cpu 5 > audit.json
```

The auditor builds the native, Go, Java, Python and Storage implementations and emits one JSON report. The main runner's JavaScript and TypeScript variants are checked by `test_script.py` and are not yet included in this auditor's report.
It exits 0 when all applicable checks pass and 1 when a check or setup fails.
Use `--workload sieve`, `--workload queens`, `--workload mandelbrot`,
`--workload permute`, or `--workload storage` to select workloads. Repeat the flag to select several.
`--rounds` overrides the default full forward and reverse rotation of process
batches across implementations.

- Runtime probes compare results before and after each batch with independently
  computed checksums at two sizes. Fixed-size upstream adapters and the C++
  Mandelbrot adapter that reports a fixed success value fail this check.
- `nm` and `objdump` check x86-64 ELF exports and calls through the PLT to
  functions defined in the same library. Zorn cell checks also reconcile
  generated and native trap-site counts and compare the artifact with a rebuild
  using the checked runtime header and shipping compiler flags.
- Native Sieve and Queens checks require a successful run and a different
  checksum after suppressing the detected stores in a temporary copy of the
  library. The Java checks look for array reads and writes in bytecode. The
  fixed upstream Queens adapters that never read their finished boards and the
  Storage adapters that report a node count without checking stored child and
  leaf contents fail the output check.
- Permute undoes every swap, so suppressing all swap stores at once leaves both
  the count and the final array unchanged. Instead, the auditor suppresses one
  detected store at a time. A one-element run swaps an element only with
  itself, so a lost swap store leaves its count of 3 intact, while a lost count
  store does not. The check passes when one suppression keeps that run correct
  and makes the six-element run report 0 for an unrestored array. Upstream
  adapters, which report the count without reading their arrays, fail it.
- Each process batch must include at least 5 ms of timed work. The auditor
  multiplies batched per-invocation values by the step count and sums individual
  invocation timers for Java and Storage. It compares round 0 with the median
  of subsequent rounds and flags spikes above 25%.

- **C baseline:** ISO C17 references use the same inline array/board layouts and checksum outputs as the native ports, built by GCC and, when available, Clang. `-O2` uses the full generated-C flags (`-std=c17 -fPIC -shared -fvisibility=hidden -fno-strict-aliasing -ffp-contract=off` and warning flags); `-O3` changes only the optimization level. The host supplies the input size after initialization, before validation and timing, to both cell and reference state. Matched native Sieve supports sizes 1–33,554,432, Queens 1–12 and Permute 1–11. Upstream C++ Sieve, Queens and Permute remain fixed at 5,000, eight and six.
- **Repeated work:** The C Queens kernel reads a C17 volatile local size for each solve, so all ten board resets and solutions remain observable to the optimizer without nonstandard assembly. All ports consume the result, and all matched Queens ports check the written board.
- **Visibility and linkage parity:** C++ shared objects (`C++ (upstream)` and `C++ (matched)`) compile with `-O2 -ffp-contract=off -fPIC -shared -fvisibility=hidden` (matching Zorn's hidden visibility so recursive C++ calls do not pay `@plt` overhead). Rust compiles with `-C opt-level=2 -C relocation-model=pic --crate-type=staticlib` and links statically into its reference DSO. Zig compiles with `-target native -mcpu baseline -fPIC -fcompiler-rt` in both ReleaseSafe and ReleaseFast, then links statically into the same hidden-visibility adapter; its archive symbols are hidden with `--exclude-libs,ALL`.
- **Layout parity:** `C++ (upstream)` preserves unmodified AWFY C++ (`std::any`, by-value `std::array<bool, 5000>` in Sieve, per-solve `new[]`/`delete[]` in Queens, and an uninitialized `new int32_t[6]` per Permute invocation). Matched native implementations keep Sieve flags in benchmark state and Queens boards and Permute arrays on the stack, and report a direct `uint64_t` checksum.
- **Dead-store prevention:** The matched Queens ports observe every active `queen_rows` entry (`>= 0` and column sum `== size * (size - 1) / 2`) on every solve. The matched Permute ports read every active element after the recursion. Rust, Zig, and `C++ (matched)` also use optimization barriers around the board reset and solve, and around the permutation.
- **Safety:** Both Zorn variants run through guarded cell entry with bounds checks, integer overflow checks, stack checks, and safepoints enabled. Zig ReleaseSafe enables runtime safety checks; ReleaseFast disables them. Differences between these modes also include compiler optimization effects, so they do not isolate an exact cost of Zorn's checks or guard. The separate [steady-state ablation](../steady/NOTES.md#variants-attributing-the-overhead) measures individual Zorn check variants.

### List linked-list recursion

`list_bench.py` runs AWFY's Takeuchi recursion on three newly built singly linked
lists of lengths 15, 10 and 6. Every invocation traverses the returned tail and
checks that its length is **10**. Zorn stores each node in an `Arena<Node>`
and follows `Handle<Node>` links; it frees all 31 nodes and checks that the
arena is empty before dropping it. The comparison uses the unmodified upstream
C++, Java, Node.js and Python kernels, a Rust heap port, a Go heap port, and a
C++ port using checked generational arena handles. The matched C++ arena uses
separate slot and generation vectors, though vector growth and Zorn arena
growth have different temporary allocation lifetimes.

```sh
bench/docker/run.sh test
bench/docker/run.sh --cpu 5 -- python3 -IB bench/cross-language/list_bench.py /opt/awfy --cpu 5 > list-run.json
```

The runner builds all eight variants in the same container, rotates the order
across forward and reverse rounds, and records individual invocation latencies,
summary percentiles, process peak RSS and machine conditions. Zorn timing
includes a fresh domain, state initialization, guarded invocation and domain
destruction. C++ and Rust tear down their allocations inside the invocation;
managed runtimes can reclaim later. The JVM and V8 warmup depends on the chosen
counts. RSS includes each runtime and harness.

A separate, untimed run reports memory in bytes; these measurements have
different scopes and must not be interpreted as directly comparable allocator
overhead:

- Zorn records the peak live domain payload, including the state and both
  old and replacement arena buffers during growth, by wrapping domain allocation.
- C++ and Rust count peak requested live heap bytes in their kernels, including
  temporary vector growth but excluding allocator headers and fragmentation.
- Java uses the JDK instrumentation API to sum the shallow sizes of the 31 live
  upstream node objects at the point all three lists have been constructed. The
  nodes' small integer values use cached boxed integers; the probe excludes JVM,
  reflection, and unrelated heap objects.
- Go samples runtime `HeapAlloc` after construction while all three lists remain
  live; Node samples `heapUsed` after each list construction and after the call.
  Both include runtime and probe allocations and report their pre-call baselines.
  These are sampled heap high-water values, not allocator-level peaks.
- Python's `tracemalloc` reports peak traced allocations during a separate
  invocation, excluding allocations made before tracing began.

The memory probes validate the same tail-length oracle and run separately from
the latency measurements. The recorded values expose their individual scopes in
`memory`, alongside the process RSS retained in each timed run.


A recorded run on 7 December 2026 used CPU 1 of an Intel Core Ultra 7 255H
in the shared container. AC was online, the governor was `powersave` and the
energy preference was `performance`. Sixteen balanced rounds used 150 warmup
and 100 timed invocations per process. Latencies below summarize 1,600 samples
per implementation. The core was pinned but not isolated; the Java warmup
heuristic reported stability in 7 of 16 processes. The [raw measurements](list-reference-run.json)
include the samples, environment, toolchains and source hashes.

| Implementation | Median (µs) | p95 (µs) | Peak bytes and scope |
|---|---:|---:|---|
| Zorn (arena) | 64.302 | 544.631 | 968 domain payload |
| C++ (upstream) | 11.473 | 11.917 | 744 requested heap |
| C++ (matched arena) | 55.240 | 65.772 | 832 requested heap |
| Rust | 11.399 | 12.096 | 496 requested heap |
| Go | 11.871 | 87.320 | 50,880 sampled heap, baseline 50,384 |
| Java (upstream) | 13.112 | 17.510 | 496 live node objects |
| Node.js (upstream) | 18.340 | 22.885 | 4,258,224 sampled heap, baseline 4,242,952 |
| Python (upstream) | 460.938 | 2463.444 | 6,144 traced allocations |

The memory columns have the different scopes described above and should not be
read as equivalent whole-process heap measurements.

### Retained memory and allocation churn

`memory_bench.py` compares compiled Zorn with C++, Rust, Zig, Go,
Node.js, Python, and Java with G1GC, ZGC and SerialGC. Each Java collector is
run once with its default heap sizing and once with `-Xms512m -Xmx512m`. It
requires the shared benchmark image and Linux `/proc/<pid>/smaps_rollup`.

```sh
bench/docker/run.sh test
# Use a CPU from `taskset -pc $$`; 5 is an example.
bench/docker/run.sh --cpu 5 -- python3 -IB bench/cross-language/memory_bench.py --cpu 5 > memory-run.json
# Short verification run covering every language and all three working-set sizes:
bench/docker/run.sh --cpu 5 -- python3 -IB bench/cross-language/memory_bench.py --cpu 5 --samples 2 --warmup 1 > memory-smoke.json
```

Each process retains a table of 1, 16 or 128 MiB of payload in 4 KiB blocks,
then repeatedly creates and checks another table of the same size before
releasing it. The first and last byte of every block are touched and summed;
checkpoints and every iteration must produce `3 * block_count`. The retained
table is checked again after timing. Zorn stores blocks inline in an
`Arena<Block>` in a long-lived cell domain, and creates a separate cell domain
for every transient table. The other implementations use a table of separately
allocated blocks; the table representation, allocator, managed heap layout and
runtime checks therefore differ. The comparison measures these real choices,
not identical allocation calls or a synthetic memory-only baseline. C++ and
Rust release their blocks individually; Zig uses the C allocator. Python uses
reference-counted `bytearray`s, while Go, Java and Node.js reclaim unreachable
tables according to their runtimes. Node.js uses `Uint8Array` backing stores.

For each process the JSON report includes:

- Peak `ru_maxrss` from `wait4`, including startup, warmup and the complete
  timed run. A small native parent reaps the actual measured process, avoiding
  inheritance of the Python runner's high-water mark.
- PSS at two untimed checkpoints: first with the retained table live, then
  with both tables live. The child waits while the runner reads
  `/proc/<pid>/smaps_rollup`; these are snapshots, not a sampled peak PSS.
- For Zorn, each checkpoint's `zorn_domain_bytes` and
  `domain_overhead_ratio = (domain_bytes - payload_bytes) / payload_bytes`.
  This is the runtime's live payload accounting, including state, arena
  capacity and generation arrays. It excludes mapping headers, page rounding,
  uncommitted pages and the allocator's own metadata; use RSS/PSS for process
  footprint.
- Every timed cycle in nanoseconds, its nearest-rank p99 and p99.9, and
  payload allocation throughput in MiB/s (logical transient payload divided by
  the sum of cycle times). Each cycle includes table allocation, initialization,
  checksum and release of its reference or domain. The native adapters and
  Zorn additionally report individual release times.
- Java GC logs and the p99/p99.9 of logged stop-the-world `Pause` events, when
  present. Go GC trace lines and their first and last stop-the-world phases are
  reported separately in the same form. The cycle percentiles are observable
  latency spikes, not isolated GC pauses: they include scheduling, page faults,
  allocation and other work. JVM and Go GC events cover startup and warmup too and
  are not matched to individual cycles. A run with no logged pauses reports
  `null` for their summary. GC logging is enabled during measurement and can
  affect the timings.

The default 1,000 timed cycles give the p99.9 at least 1,000 observations per
process but can allocate hundreds of GiB cumulatively and take considerable
time. `--samples`, `--warmup`, `--rounds` and `--sizes` change the experiment;
short smoke runs validate behavior but do not establish tail latency. Each round
uses fresh processes and rotates execution order; use at least 13 rounds to
cover all starting positions. Record the full JSON, host/container conditions,
compiler versions and source hashes for comparisons. The shared wrapper pins
all implementations, including Zorn, to the same CPU and builds them in
the same container. RSS, PSS and timings include the language-specific runtimes
and harnesses, rather than subtracting a baseline.

### Graph and pathfinding

The [graph suite](graph/README.md) compares Dijkstra, A*, BFS/DFS and Kahn
topological sort across nine toolchain variants on reproducible graphs. It
checks complete visitation orders and collects time, hardware counters and
peak RSS.

A recorded comparison on 7 December 2026 used CPU 0 of an Intel Core Ultra 7
255H in the shared container at revision `5b256eb`, before the later Netty HTTP
image addition, graph oracle import isolation and shared host changes. It used
18 balanced rounds per case. AC was offline;
the governor was `powersave` and the energy preference `performance`. The core
was pinned but not isolated from other work. Each A* sample also checked the
complete reconstructed path. The table shows median wall time in milliseconds
for 200,000 vertices; Dijkstra RSS is the maximum process peak across its
rounds. The two Dijkstra miss columns are median scaled **whole-process**
hardware counts in millions, including startup and output. [Raw measurements](graph-reference-run.json)
contain all sizes, counts, source hashes and individual observations.

| Implementation | Dijkstra ms | A* ms | BFS ms | DFS ms | Topological ms | Dijkstra RSS MiB | Branch misses M | Cache misses M |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| Zorn (gcc) | 300.30 | 87.27 | 202.26 | 133.08 | 333.18 | 27.85 | 2.52 | 3.62 |
| Zorn (clang) | 302.14 | 91.57 | 209.43 | 139.89 | 339.72 | 27.83 | 2.67 | 3.73 |
| C++ | 126.17 | 37.43 | 64.62 | 60.07 | 79.03 | 22.61 | 2.71 | 1.44 |
| Rust | 117.37 | 32.96 | 69.15 | 62.28 | 78.07 | 26.06 | 1.03 | 1.71 |
| Go | 249.65 | 65.92 | 103.81 | 101.91 | 125.13 | 45.22 | 2.70 | 2.35 |
| Zig | 102.03 | 18.91 | 28.77 | 26.72 | 43.88 | 13.32 | 2.35 | 0.90 |
| Java | 758.17 | 318.21 | 490.76 | 396.76 | 691.90 | 109.34 | 13.05 | 8.82 |
| Node.js | 796.10 | 310.31 | 762.60 | 552.45 | 888.08 | 232.93 | 6.32 | 17.34 |
| Python | 1366.83 | 547.06 | 1119.25 | 724.33 | 1279.85 | 116.36 | 5.28 | 22.41 |

These are cold, single-invocation process samples; Java and Node.js are not
established at JIT steady state. Data layouts, reclamation and runtime overhead
differ between ports. See the [method](graph/README.md) before comparing ratios.

### String-key hash maps

`hashmap_bench.py` compares the `stdlib/textmap` u64 specialization with Rust
`HashMap`, C++ `std::unordered_map`, Go `map`, Java `HashMap`, Node.js `Map`,
and Python `dict`. It builds every adapter and Zorn inside the shared
container and defaults to 1,000, 10,000, 100,000, and 500,000 entries.

```sh
bench/docker/run.sh test
# Select a CPU available in taskset -pc $$; 0 is an example.
bench/docker/run.sh --cpu 0 -- python3 -IB bench/cross-language/hashmap_bench.py --cpu 0 > hashmap-run.json
# Short integration run at two smaller sizes:
bench/docker/run.sh --cpu 0 -- python3 -IB bench/cross-language/hashmap_bench.py --cpu 0 --sizes 17,1000 --rounds 1 > hashmap-smoke.json
```

Each process prepares the same eight-character, zero-padded lowercase hexadecimal
keys and a list of lookup ranks before timing. A run records one batch for each
operation and count:

- Insert into a fresh map, including the first allocation and growth. A separate
  pre-sized insert is measured for C++, Rust, Go, and Java; the reservation or
  capacity hint is inside the timer. `textmap`, Node.js, and Python have no
  corresponding public reservation operation. The Java constructor and Go
  hint may defer actual allocation; the implementations' policies differ.
- Lookup every present key, lookup the same number of absent keys, and mixed
  lookup with alternating hits and misses. The mixed access ranks use a fixed
  32-bit LCG seed of 1, multiplier 1664525 and increment 1013904223; the upper
  24 bits choose a uniformly distributed power-of-two band and an offset in
  that band. Rank is `(2^band - 1 + offset) % n`. This is a deterministic
  dyadic approximation to a Zipf-like distribution, not an exact Zipf sampler.
- Increment each existing value, remove and reinsert each key at constant map
  size (one churn operation is a delete/insert pair), delete all keys, and
  iterate all entries. The standalone deletion timing, alongside churn at each
  size, exposes changes in deletion scaling. The delete batch shrinks the map;
  the churn batch keeps it at the initial occupancy between pairs.

Key generation and map population for lookup, update, churn, deletion, and
iteration are outside the timer. Timed iteration includes a checksum over the
key bytes and values. Every operation is followed by an untimed full-map
iteration: its order-independent 32-bit sum of `FNV-1a(key) XOR value`, the
operation result, and the final entry count are checked against an independent
oracle. The Zorn host performs the final verification in a separate guarded
step outside the timer. A failed result, missing RSS, or nonpositive duration
fails the run. RSS is the process high-water mark in KiB from `wait4`, including
runtime startup, prepared keys, the map, the harness, and verification; it is
not a map-only measurement.

The report contains every sample, medians, nanoseconds per key (per pair for
churn), peak RSS, execution order, tool versions, source hashes and CPU settings.
The default 14 rounds rotate all seven starting positions once in each direction.
Each phase starts a fresh process. Rounds do not warm
up the JVM or V8 in that process before its measured batch; short batches and
single-round results can be dominated by compilation, startup, scheduling or
allocator effects. Treat the machine's settings and competing load as part of
the result.

Implementations use their normal APIs, so their data layout, string ownership,
hash function, resize policy, and reclamation differ. Zorn, C++ and Rust
copy owned keys on insertion; Java, Go, Node.js and Python retain their string
values. Java and the dynamic languages can cache string hashes. An update mutates
an entry in Zorn, C++ and Rust; Go, Java, Node.js and Python use their
native map update operations, which may perform additional lookups or allocate
boxed values. Zorn uses its checked operations, safepoints and guarded
cell dispatch. These measurements include those real costs and should not be
read as an isolated hash-function or allocator comparison.

A seven-round run on 7 December 2026 used CPU 12 of an Intel Core Ultra 7
255H. Each implementation occupied each starting position once; the run did
not include the reverse rotation. At both endpoint checks AC was offline, the
CPU governor was `powersave` and the energy preference was `performance`.
The CPU was pinned but not isolated from other workloads. The
[raw report](hashmap-reference-run.json) records every operation and sample,
source hashes, versions and conditions. These results describe that run;
managed-runtime batches have the warmup limits described above.

The table shows median nanoseconds per deleted key at each initial map size,
median nanoseconds per delete/insert pair at 500,000 keys, and the largest
median process peak RSS across that size's phases. RSS includes the prebuilt
keys and the runtime, so it is not the map's memory alone.

| Implementation | Delete 1k | Delete 10k | Delete 100k | Delete 500k | Churn 500k | Peak RSS 500k (MiB) |
|---|---:|---:|---:|---:|---:|---:|
| Zorn | 1,889 | 2,242 | 2,048 | 2,169 | 5,230 | 5,899 |
| C++ | 57 | 64 | 85 | 258 | 420 | 72 |
| Rust | 41 | 57 | 90 | 201 | 236 | 121 |
| Go | 44 | 59 | 67 | 201 | 226 | 77 |
| Java | 187 | 382 | 79 | 45 | 86 | 155 |
| Node.js | 66 | 88 | 96 | 82 | 201 | 225 |
| Python | 69 | 83 | 90 | 126 | 414 | 145 |

The 500,000-key Zorn process used approximately 5.8 GiB at its peak in
this run. Its prepared key strings and the map's owned keys each use the
runtime's allocation domain; allow for that footprint when running the full
suite.

## Sorting and searching

`sort_bench.py` compares the same five kernels in Zorn, C, C++, Rust, Java,
Go, Zig, Node.js and Python. It builds every implementation in the shared image
and reports each sample, the median, compiler versions, source hashes and the
cell bundle identity. The default matrix is 10,000, 100,000 and 1,000,000
values, both `i64` and `String`, four distributions and all five algorithms.
For example, on an available CPU:

```sh
bench/docker/run.sh --cpu 5 -- python3 -IB bench/cross-language/sort_bench.py --cpu 5
# Shorter targeted run; sizes may also be supplied for development.
bench/docker/run.sh --cpu 5 -- python3 -IB bench/cross-language/sort_bench.py \
  --cpu 5 --sizes 10000 --distributions random duplicates --algorithms radix binary_search
```

The input is generated with the 32-bit LCG seed `0x12345678` (multiplier
1664525, increment 1013904223). Random values span the signed 32-bit range in
`i64`; nearly sorted values exchange adjacent positions at the start of each
100-element block; reverse values descend; duplicate-heavy values have 16
possible keys. Strings are the same signed values biased by 2^31 and encoded as
fixed-width ten-digit ASCII, so byte order and numeric order agree. This suite
measures these fixed-width strings, rather than arbitrary-length Unicode text.

Quicksort uses a midpoint pivot and three-way partitioning, mergesort uses a
bottom-up auxiliary buffer, heapsort uses a binary max heap, and radix sort uses
stable least-significant-byte passes (four for the biased integer, ten for the
text). Binary search computes lower bounds for one query per element, alternating
a present key at `(q * 7919) % n` and a missing key above the generated range.
The host prepares search input in sorted order before the timer; the Zorn
cell prepares it with the same quicksort and the other implementations read the
independently prepared ordered input. No standard-library sort is measured.

Each invocation starts from the same input. Preparation, validation and input
I/O are outside the timed interval. After **every** warmup and timed invocation,
the implementation verifies adjacent sortedness and compares both the XOR and
the wrapping sum of per-element FNV-1a hashes against an independently computed
input checksum. Integers hash their biased four-byte little-endian value; text
hashes its ten ASCII bytes. Search results are also checked for both misses and
the first matching position for hits, including duplicates. The checks are
non-cryptographic, but the paired multiset checks detect changes that XOR alone
would miss when duplicate values cancel. Any failed verification aborts the run.

Strings use each language's ordinary representation: Zorn moves owned
`String` values between `Seq` buffers; C and Zig use owned null-terminated
strings, and managed languages retain string references. C and Zig share the C
input, timing and verification launcher; the measured Zig algorithms themselves
are Zig. The runner performs warmup within each language process and rotates the
language order across rounds. Runtime and GC behavior still differ by language;
use multiple rounds and enough warmup for the question being measured, and do
not treat a single sample as a stable performance claim.

## UTF-8 text, CSV, and access logs

The [text suite](text/README.md) compares strict UTF-8 validation, substring
search, boundary-aware slicing, code-point iteration, RFC 4180 CSV and
structured access-log parsing across Zorn, C++, Rust, Go, Zig, Python,
Node.js and both Java string and UTF-8 byte views. It generates 1, 16 and
64 MiB ASCII and multilingual corpora and rejects malformed UTF-8. Its report
includes throughput, peak RSS and allocation counts with their measurement
scopes.

### Sustained HTTP/1.1 load

The [HTTP load suite](http_load/README.md) compares the shipped Zorn
server with C++, Rust, Go, JDK HTTP server, Netty, Node.js and Python under
concurrent close and persistent connections. It checks every response and
request counter, exercises malformed and oversized inputs, and reports
throughput, tail latency, CPU and peak RSS.

A [full reference run](http-load-reference.json) on 7 December 2026 used CPU 13
of an Intel Core Ultra 7 255H, with 10,000 timed requests after 256 warmup
requests in each of 232 supported tiers. The implementations ran once in a
fixed order. The pinned CPU was not isolated, other host work was active, and
the clients shared the CPU with the server; interpret the results accordingly.
The recorded revision and source hashes identify the measured code.

### Process, pipe, poll and Unix RPC primitives

The [sysio suite](sysio/README.md) compares Zorn (its process broker, a
poll-driven TCP cell and the host's Unix control socket) with C, Rust, Go, Java
and Python. It covers process spawn and reap at 1, 8 and 16 children in flight,
1–64 MiB pipe streams in both directions, loopback TCP echo fan-in across 16, 64
and 256 connections, and Unix NDJSON RPC throughput with tail latency. Every
round is checked against exit-status and checksum oracles, and every tier against
leaked descriptors, unreaped children and surviving processes. A
[reference run](sysio-reference-run.json) on one pinned CPU records all tiers.

### Embedded B+ tree and write-ahead log

The [B+ tree suite](btree/README.md) (`btree_bench.py`) compares one in-memory
B+ tree key-value engine with fanout 64 in Zorn (`Arena<Node>` and
`Handle<Node>`), C, C++, Rust, Go, Java and Node.js: 100,000 inserts, point
lookups, range scans and deletes, then a write-ahead log of the same mutations
written buffered and with `fdatasync` group commits, and a crash-recovery replay
that stops at a torn tail. Every round must match an oracle's digests, tree
shape and WAL bytes. It reports ops/s, p95/p99 latency, WAL and fsync
throughput and peak RSS. Zorn has no sync import, so its group-commit tiers are
reported as unsupported.

## Binary trees and DNA

The [binary-trees, FASTA, and reverse-complement suite](benchgame_dna/README.md)
compares fresh tree allocation and exact DNA output across Zorn, native
languages, Java's G1GC/ZGC/SerialGC, Go, Node.js, and Python in the shared
container.
A one-round [verification run](benchgame-dna-verification-run.json) records
all requested sizes, raw wall times, node throughput, process peak RSS, source
hashes, and output digests; it is a smoke run, not a steady-state comparison.
The CPU was not isolated, other work was active, and AC power was reported offline.

## Regex state machines and source lexer

The [regex and lexer suite](regex_lexer/README.md) runs a Thompson-NFA
simulation, a lazily built DFA and a source lexer in Zorn, C, C++, Rust, Zig,
Go, Java, Node.js and Python. It compares the standard-library regex engines
of C, C++, Go, Java, Node.js and Python as separate controls. Pathological
patterns check that the simulation's step count is exactly linear in the input
size. Every match count, step count, DFA state count and token-stream hash must
equal the independent oracle.

## Binary text and bounded HTTP

[The shared-corpus I/O benchmark](stream/README.md) compares strict UTF-8
word counting and bounded HTTP/1.1 request parsing across eleven adapters.
It reports fresh-process CLI timings and ordered in-process timings separately.

## Cold startup, binary/bundle size, and compile time

The [cold startup, size, and compile-time suite](startup_size_compile/README.md)
(`startup_size_compile_bench.py`) measures clean compile time, incremental
single-function rebuild time, stripped and unstripped artifact/bundle sizes, and
cold process startup latency (median and p95 across 20 fresh processes) plus cold
peak RSS (KiB) on identical 50 LOC and 2,000 LOC programs across Zorn
(GCC, Clang, and direct `zorn-host`), C (GCC/Clang), C++ (G++), Rust
(`rustc`), Go, Java (`javac` + HotSpot and GraalVM `native-image`), Zig,
Node.js, and Python inside the shared benchmark container.
