# Cross-language cold startup, artifact size, and compile-time benchmark

`startup_size_compile_bench.py` measures end-to-end developer and deployment overhead
across **agentlang** (GCC, Clang, and direct `agentlang-host`), **C (GCC/Clang)**,
**C++ (G++)**, **Rust (`rustc`)**, **Go**, **Java (`javac` + HotSpot and GraalVM
`native-image`)**, **Zig**, **Node.js**, and **Python** inside the shared benchmark
container (`bench/docker/`).

## Workloads

All implementations execute the same wrapping 64-bit unsigned integer pipeline over
a small `State { value, steps }` record and print the final unsigned decimal value
to stdout. Every invocation reads a seed from argv to keep the workload dependent on runtime
input. An independent Python oracle checks the base build on two seeds (by default
`42` and `1337`) and checks the edited build on the primary seed.

- **Small (`small`, 50 LOC):** Single source file with 4 worker functions (`work_0`..`work_3`).
  Exact physical line count in `agentlang` is 50 lines (zero blank or comment padding);
  the other languages range from 46 to 59 lines using their idiomatic standard I/O.
  The incremental edit changes one constant in `work_0`.
- **Medium (`medium`, 2,000 LOC):** Multi-module program with 8 library modules
  (`m0`..`m7`) chained linearly (`m{i}` calls `m{i-1}::work_0`) plus an entry module,
  totaling 158 worker functions. Exact physical line count in `agentlang` is 2,000 lines;
  the other languages range from 1,657 (Python, without closing braces) to 1,993 lines.
  The incremental edit changes one function (`work_0`) in the leaf module (`m7`), which
  only the entry module imports.

## Methodology and fairness notes

- **Timing and RSS:** Every timed compile and cold process runs under `measure.c`
  (`-std=c17 -O2 -Wall -Wextra -Wpedantic -Werror`), which records `CLOCK_MONOTONIC`
  around `fork`/`execvp`/`wait4` and reads Linux `rusage.ru_maxrss` (KiB) from a small
  native parent so the Python coordinator's resident memory is never inherited.
  `ru_maxrss` reports the highest per-process peak in the waited child tree.
  `agentlang run` includes the CLI and the host it launches. The direct host row
  measures the C17 runtime process. Startup timing includes execution through exit.
  Filesystem caches stay warm across fresh processes.
- **Clean vs. incremental compile:**
  - `agentlang (gcc)` / `agentlang (clang)`: `agentlang build` emits and qualifies one
    translation unit (`generated.c` → `cell-*.so`) per bundle, so both clean and
    single-function rebuild measure full bundle rebuilds. (See `bench/COMPILER-SCALING.md`
    for live-patch stage timings.)
  - C / C++: Clean medium builds compile all 9 translation units (`-O2 -c`) and link;
    incremental rebuild recompiles only `m7` and relinks.
  - Rust: Clean builds run `rustc --edition=2021 -C opt-level=2`; incremental rebuilds
    prime `-C incremental=<dir>` on the base source, edit one file, and time the
    incremental rebuild.
  - Go: Standard-library cache is pre-warmed outside timed rounds. Clean builds use a
    unique module path per round so every project package (`m0`..`m7` + `main`) compiles
    fresh; incremental rebuilds reuse the same module path and cache after editing `m7`.
  - Java (HotSpot): Clean builds run `javac -d classes *.java`; incremental rebuilds run
    `javac -cp classes -d classes <edited>.java`. JAR packaging runs outside the
    timed build. Cold startup uses the runnable JAR.
  - Java (GraalVM `native-image`): Clean builds run `$GRAALVM_HOME/bin/javac` on all
    sources plus `native-image`; incremental rebuilds recompile only the edited `.java`
    file and re-run `native-image` (closed-world AOT).
  - Zig: `ZIG_GLOBAL_CACHE_DIR` (`compiler-rt`) is pre-warmed outside timed rounds.
    Clean builds use a fresh local `--cache-dir`; incremental rebuilds reuse that cache.
  - Node.js / Python: No AOT compile step (`null` in JSON). Python runs with `-sEB`
    (no user site-packages, no `PYTHON*` env vars, no `.pyc` writes, preserving local
    module imports).
- **Artifact sizes (unstripped and stripped):** Every stripped artifact is re-verified
  against the numerical oracle before recording its byte size.
  - `agentlang`: Full `.albundle` directory (`cell-*.so`, `generated.c`, `agentlang_rt.h`,
    `ir.json`, `manifest.json`, `source.al`), plus `cell-*.so` individually via
    `agentlang-host (gcc)`, stripped with `strip --strip-unneeded`. Shared runtime sizes
    (`agentlang` CLI and `agentlang-host` unstripped/stripped) are recorded in `runtime_sizes`.
  - C / C++ / Rust / GraalVM `native-image`: Native executable, stripped with `strip --strip-all`
    (GraalVM builds with `-H:-DeleteLocalSymbols` to retain local symbols before stripping).
  - Go: Native executable, stripped with `-ldflags="-s -w"`.
  - Zig: Native executable (`-O ReleaseSafe`), stripped with `-fstrip`.
  - Java (HotSpot): Runnable `.jar` (and raw `.class` totals in JSON), stripped with `javac -g:none`.
  - Node.js / Python: Total source bytes on disk (`stripped_bytes: null`).
- **Cold startup:** 20 fresh processes per implementation in balanced forward/reverse
  rotated order, reporting median and nearest-rank p95 latency (ms) and peak RSS (KiB).

## Reproduce

```sh
# Run all cross-language tests (0 skips) inside the shared container
./bench/docker/run.sh test

# Pick an available CPU from `taskset -pc $$` (11 below is an example)
./bench/docker/run.sh --cpu 11 -- \
  python3 -IB bench/cross-language/startup_size_compile_bench.py --cpu 11 \
  > startup-size-compile.json
```
