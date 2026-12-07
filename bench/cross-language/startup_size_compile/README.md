# Cross-language cold startup, artifact size, and compile-time benchmark

`startup_size_compile_bench.py` measures end-to-end developer and deployment overhead
across **agentlang** (GCC, Clang, and direct `agentlang-host`), **C (GCC/Clang)**,
**C++ (G++)**, **Rust (`rustc`)**, **Go**, **Java (`javac` + HotSpot and GraalVM
`native-image`)**, **Zig**, **Node.js**, and **Python** inside the shared benchmark
container (`bench/docker/`).

## Workloads

All implementations execute the same wrapping 64-bit unsigned integer pipeline over
a `State { value, steps }` record and print the final value as unsigned decimal.
Every invocation reads a seed from argv. An independent Python oracle checks the
base build on two seeds (by default `42` and `1337`) and the edited build on
the primary seed.

- **Small (50 LOC)** uses one source file and four worker functions,
  `work_0` through `work_3`. The agentlang program has 50 physical lines.
  The other implementations range from 46 to 59 lines. The edit changes
  one constant in `work_0`.
- **Medium (2,000 LOC)** chains eight library modules (`m0` through `m7`) and
  an entry module. Module `m{i}` calls `m{i-1}::work_0`. The agentlang program
  has 2,000 physical lines and 158 worker functions. The other implementations
  range from 1,657 to 1,993 lines. The edit changes `m7::work_0`, which only
  the entry module imports.

## Timing and memory

The C17 launcher (`measure.c`) times each build or startup from `fork` through
`wait4` using `CLOCK_MONOTONIC`. Linux `ru_maxrss` reports the highest
per-process peak in the waited child tree in KiB. A small native parent
launches the process so it inherits the launcher's memory footprint instead
of the Python coordinator's. `agentlang run` includes the CLI and the host it
launches. The direct host row measures the C17 runtime process.

Each implementation runs in 20 fresh processes per workload, in rotating
forward and reverse order. Startup timing includes execution through exit.
Filesystem caches stay warm across processes. The report includes median and
nearest-rank p95 latency in milliseconds and peak RSS in KiB.

## Clean builds and single-function rebuilds

- `agentlang build` emits and qualifies one C translation unit per bundle.
  Clean and edited builds both time the full bundle build.
  See [compiler scaling](../../COMPILER-SCALING.md) for live-patch stage timings.
- C and C++ compile all nine medium translation units with `-O2 -c` and link.
  An incremental rebuild compiles the edited unit and relinks.
- Rust clean builds use `rustc --edition=2021 -C opt-level=2`. The incremental
  build uses a `-C incremental=<dir>` cache primed with the unedited source.
- Go primes the standard library cache before timing. A unique module path
  per clean round forces project packages to compile again. The rebuild
  keeps that round's module path and cache.
- HotSpot clean builds compile all Java sources with `javac -d classes`.
  Rebuilds compile the edited file with `javac -cp classes -d classes`.
  JAR packaging runs outside the timed build. Cold startup uses the runnable JAR.
- GraalVM clean builds compile all Java sources with `$GRAALVM_HOME/bin/javac`
  and run `native-image`. Rebuilds compile the edited Java file and run
  closed-world AOT compilation again.
- Zig primes the global compiler-rt cache before timing. Each clean build
  uses a fresh local `--cache-dir`. Its rebuild reuses that local cache.
- Node.js and Python execute from source and report `null` compile times.
  Python uses `-sEB` to disable user site-packages, ignore `PYTHON*` environment
  variables, and suppress `.pyc` writes while allowing local imports.

## Artifact sizes

The suite verifies each stripped artifact against the oracle before recording
its size.

- The agentlang rows report the full `.albundle`. The direct host row reports
  the cell shared object. The size calculation replaces the shared object's size
  with its size after `strip --strip-unneeded`. The report lists the shared CLI
  and host executable sizes under `runtime_sizes`.
- C, C++, Rust, and GraalVM use `strip --strip-all` on their executables.
  GraalVM builds with `-H:-DeleteLocalSymbols` to retain local symbols before
  stripping.
- Go rebuilds with `-ldflags="-s -w"`. Zig rebuilds with `-fstrip`.
- HotSpot reports runnable JAR bytes and raw class-file totals. The stripped
  JAR uses classes built with `javac -g:none`.
- Node.js and Python report total source bytes and `null` stripped sizes.

## Reproduce

```sh
# Run all cross-language tests (0 skips) inside the shared container
./bench/docker/run.sh test

# Pick an available CPU from `taskset -pc $$` (11 below is an example)
./bench/docker/run.sh --cpu 11 -- \
  python3 -IB bench/cross-language/startup_size_compile_bench.py --cpu 11 \
  > startup-size-compile.json
```

## Reference run

The run on 7 December 2026 used CPU 4 of an Intel Core Ultra 7 255H in the
shared benchmark container. The workstation used the `powersave` governor and the
`power` energy preference on that core. Other workstation processes shared the CPU.
Each implementation used 20 fresh processes per workload. The build figures use three rounds except for GraalVM, which used one.
The raw samples, tool versions, exact revision and source hashes are in the
[reference JSON](../startup-size-compile-reference-run.json).

The shared `agentlang` CLI occupied 9,713,480 B.
The host occupied 336,616 B unstripped and 305,376 B stripped.

The RSS column shows the median of the per-process peak measurements.
The JSON also records p95 and all individual measurements.

### Small (50 LOC)

| Implementation | LOC | Clean (ms) | Rebuild (ms) | Unstripped (B) | Stripped (B) | Startup median (ms) | Startup p95 (ms) | Peak RSS (KiB) |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| agentlang (gcc) | 50 | 665.5 | 762.2 | 163,550 | 161,742 | 15.37 | 17.11 | 4,266 |
| agentlang (clang) | 50 | 738.2 | 777.8 | 159,280 | 157,592 | 15.71 | 16.40 | 4,266 |
| agentlang-host (gcc) | 50 | — | — | 48,896 | 47,088 | 12.62 | 13.06 | 3,284 |
| C (GCC) | 56 | 174.6 | 166.4 | 16,024 | 14,480 | 1.12 | 1.44 | 1,740 |
| C (Clang) | 56 | 199.2 | 195.6 | 16,040 | 14,496 | 1.03 | 1.54 | 1,788 |
| C++ (G++) | 56 | 871.5 | 856.6 | 17,360 | 14,672 | 2.52 | 2.83 | 3,982 |
| Rust (rustc) | 51 | 373.8 | 323.3 | 448,728 | 340,888 | 1.35 | 1.70 | 2,120 |
| Go | 58 | 564.4 | 553.5 | 2,415,490 | 1,515,680 | 2.14 | 9.01 | 1,788 |
| Java (HotSpot) | 53 | 2,159.5 | 1,945.2 | 1,617 | 1,447 | 70.27 | 75.05 | 39,280 |
| Java (GraalVM native-image) | 53 | 388,068.0 | 344,750.3 | 14,499,696 | 13,765,000 | 7.63 | 8.60 | 9,816 |
| Zig | 59 | 41,227.7 | 32,985.3 | 4,020,136 | 353,512 | 1.06 | 1.21 | 696 |
| Node.js | 50 | — | — | 1,123 | — | 61.18 | 71.11 | 45,538 |
| Python | 46 | — | — | 1,011 | — | 25.19 | 27.59 | 9,326 |

### Medium (2,000 LOC)

| Implementation | LOC | Clean (ms) | Rebuild (ms) | Unstripped (B) | Stripped (B) | Startup median (ms) | Startup p95 (ms) | Peak RSS (KiB) |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| agentlang (gcc) | 2,000 | 1,288.7 | 1,310.1 | 1,961,237 | 1,959,093 | 16.78 | 23.70 | 4,606 |
| agentlang (clang) | 2,000 | 1,284.9 | 1,314.3 | 1,956,671 | 1,954,943 | 17.24 | 23.39 | 4,564 |
| agentlang-host (gcc) | 2,000 | — | — | 565,328 | 563,184 | 13.23 | 14.88 | 3,142 |
| C (GCC) | 1,980 | 1,626.9 | 278.2 | 20,872 | 18,576 | 1.29 | 1.56 | 1,786 |
| C (Clang) | 1,980 | 1,272.4 | 252.1 | 20,888 | 18,592 | 1.25 | 1.89 | 1,784 |
| C++ (G++) | 1,980 | 3,279.2 | 372.3 | 22,288 | 18,768 | 3.21 | 5.65 | 4,000 |
| Rust (rustc) | 1,963 | 798.7 | 343.3 | 454,232 | 346,392 | 1.78 | 2.23 | 2,132 |
| Go | 1,989 | 1,042.6 | 590.9 | 2,440,146 | 1,532,064 | 2.71 | 3.02 | 1,868 |
| Java (HotSpot) | 1,973 | 4,400.6 | 2,958.5 | 12,880 | 8,540 | 98.46 | 107.42 | 39,766 |
| Java (GraalVM native-image) | 1,973 | 387,840.4 | 433,836.0 | 14,500,168 | 13,765,000 | 9.45 | 17.12 | 9,896 |
| Zig | 1,978 | 30,570.8 | 39,394.8 | 4,068,200 | 359,016 | 1.35 | 3.58 | 738 |
| Node.js | 1,993 | — | — | 37,112 | — | 98.00 | 123.26 | 49,320 |
| Python | 1,657 | — | — | 30,286 | — | 54.31 | 60.91 | 10,450 |
