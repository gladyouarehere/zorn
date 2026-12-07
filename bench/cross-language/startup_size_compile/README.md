# Cross-language cold startup, artifact size, and compile-time benchmark

`startup_size_compile_bench.py` measures end-to-end developer and deployment overhead
across **agentlang** (GCC, Clang, and direct `agentlang-host`), **C (GCC/Clang)**,
**C++ (G++)**, **Rust (`rustc`)**, **Go**, **Java (`javac` + HotSpot and GraalVM
`native-image`)**, **Zig**, **Node.js**, and **Python** inside the shared benchmark
container (`bench/docker/`).

## Workloads

All implementations execute the same wrapping 64-bit unsigned integer pipeline over
a small `State { value, steps }` record and print the final unsigned decimal value
to stdout. A runtime seed (default `42`) enters through argv on every invocation so
compilers cannot constant-fold the program away, and both base and edited builds are
checked against an independent Python oracle on two distinct seeds (`42` and `1337`).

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
  `ru_maxrss` reports the peak of the largest process in the waited child tree, not the
  sum of concurrent processes (relevant for `agentlang run`, which spawns `agentlang-host`;
  `agentlang-host (gcc)` isolates the C17 runtime directly).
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
    `javac -cp classes -d classes <edited>.java`.
  - Java (GraalVM `native-image`): Clean builds run `/opt/graalvm/bin/javac` on all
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
    (GraalVM deletes local symbols by default).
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

## Reference run

Recorded on 7 December 2026 inside the shared benchmark container on pinned CPU 11 of an
Intel Core Ultra 7 255H (`powersave` governor, `performance` energy preference; shared
workstation, core pinned but not isolated). Three compile rounds per fast compiler, one
round for GraalVM `native-image`, and 20 fresh cold startup processes per implementation.
Raw data, tool versions, and source hashes are in
[`../startup-size-compile-reference-run.json`](../startup-size-compile-reference-run.json).

Shared `agentlang` runtime binaries in this run: `agentlang-host` = 332,136 B unstripped
(301,280 B stripped), `agentlang` CLI = 8,681,280 B.

### Small (50 LOC)

| Implementation | LOC | Clean (ms) | Incr (ms) | Unstripped (B) | Stripped (B) | Startup med (ms) | Startup p95 (ms) | Peak RSS (KiB) |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| agentlang (gcc) | 50 | 232.7 | 232.7 | 163,428 | 161,620 | 12.09 | 13.77 | 4,186 |
| agentlang (clang) | 50 | 246.7 | 243.1 | 159,158 | 157,470 | 12.00 | 12.41 | 4,146 |
| agentlang-host (gcc) | 50 | — | — | 48,896 | 47,088 | 11.02 | 11.10 | 3,272 |
| C (GCC) | 56 | 57.6 | 58.1 | 16,024 | 14,480 | 0.43 | 0.49 | 1,786 |
| C (Clang) | 56 | 74.3 | 72.6 | 16,040 | 14,496 | 0.42 | 0.52 | 1,792 |
| C++ (G++) | 56 | 408.6 | 400.6 | 17,360 | 14,672 | 1.13 | 2.24 | 3,930 |
| Rust (rustc) | 51 | 151.8 | 143.0 | 448,728 | 340,888 | 0.58 | 0.64 | 2,180 |
| Go | 58 | 218.0 | 217.4 | 2,415,490 | 1,515,680 | 1.01 | 1.23 | 1,788 |
| Java (HotSpot) | 53 | 1,716.1 | 2,364.2 | 1,617 | 1,447 | 26.51 | 28.38 | 38,358 |
| Java (GraalVM native-image) | 53 | 165,860.4 | 134,344.8 | 5,376,320 | 5,376,320 | 3.90 | 4.93 | 6,654 |
| Zig | 59 | 14,369.1 | 14,724.7 | 4,020,136 | 353,512 | 0.40 | 1.36 | 730 |
| Node.js | 50 | — | — | 1,123 | — | 27.29 | 31.69 | 45,310 |
| Python | 46 | — | — | 1,011 | — | 12.60 | 14.42 | 9,288 |

### Medium (2,000 LOC, 9 modules)

| Implementation | LOC | Clean (ms) | Incr (ms) | Unstripped (B) | Stripped (B) | Startup med (ms) | Startup p95 (ms) | Peak RSS (KiB) |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| agentlang (gcc) | 2,000 | 747.5 | 745.3 | 1,961,115 | 1,958,971 | 11.77 | 12.22 | 4,428 |
| agentlang (clang) | 2,000 | 567.0 | 554.2 | 1,956,549 | 1,954,821 | 11.73 | 11.96 | 4,478 |
| agentlang-host (gcc) | 2,000 | — | — | 565,328 | 563,184 | 10.84 | 11.16 | 3,384 |
| C (GCC) | 1,980 | 428.4 | 65.9 | 20,872 | 18,576 | 0.34 | 0.38 | 1,840 |
| C (Clang) | 1,980 | 331.2 | 61.2 | 20,888 | 18,592 | 0.32 | 1.40 | 1,828 |
| C++ (G++) | 1,980 | 705.7 | 99.4 | 22,288 | 18,768 | 0.90 | 1.08 | 4,024 |
| Rust (rustc) | 1,963 | 211.9 | 82.9 | 454,232 | 346,392 | 0.45 | 0.70 | 2,136 |
| Go | 1,989 | 238.0 | 149.6 | 2,440,146 | 1,532,064 | 0.79 | 1.08 | 1,868 |
| Java (HotSpot) | 1,973 | 1,283.1 | 791.8 | 12,880 | 8,540 | 22.67 | 25.47 | 38,556 |
| Java (GraalVM native-image) | 1,973 | 109,739.4 | 91,069.5 | 5,376,320 | 5,376,320 | 2.64 | 4.23 | 6,616 |
| Zig | 1,978 | 11,077.5 | 11,065.0 | 4,068,200 | 359,016 | 0.32 | 1.73 | 732 |
| Node.js | 1,993 | — | — | 37,112 | — | 25.98 | 28.07 | 49,184 |
| Python | 1,657 | — | — | 30,286 | — | 16.38 | 18.59 | 10,356 |

These numbers describe this specific machine, container image, and workload on a non-isolated core, not universal language ratios.
