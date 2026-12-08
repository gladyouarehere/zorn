# Docker benchmark environment (`bench/docker/`)

This directory defines the shared Linux container image used for cross-language
benchmarks and their tests, so external language toolchains (OpenJDK, Go,
Node.js, Zig, LuaJIT, Ruby, etc.) stay isolated from the host machine and tests
fail rather than pass with missing prerequisites or skipped cases. Native `make test`
and release qualification do not use this image.

## Fairness rules

1. **Same container for every language (including `zorn`).** Never compare
   a host-built `zorn` binary against a containerized reference language.
   `bench/docker/run.sh` builds `zorn` inside the container (cached in a
   container-only Cargo target volume so host `compiler/target/` is untouched)
   and runs `zorn` alongside every comparison language inside that same
   container.
2. **Never benchmark disk I/O on container OverlayFS.** Temporary build and
   execution artifacts use a RAM `--tmpfs /tmp` mount. For persistent disk,
   WAL, or checkpoint benchmarks, pass `--io-dir <host-dir>` so I/O targets a
   real host filesystem mounted at `/io-work` (`BENCH_IO_DIR`).
3. **One CPU, balanced rotation.** `--cpu N` pins the container to one CPU for
   timed runs. The `focus` command pins the timed processes, not the compiler
   build, and runs under a hard deadline. It never builds the image; `run.sh
   focus --prepare` does that once. Add `--pmu` to grant `CAP_PERFMON` for hardware counter telemetry.
4. **No root-owned files on the host.** The container runs as `--user $(id -u):$(id -g)`
   and mounts linked Git worktrees cleanly (preserving `git rev-parse HEAD`).

## Installed toolchains

The Dockerfile pins the Arch base digest, package repository date and AWFY revision.
The wrapper tags the image by Dockerfile hash and builds it on first use. Installed:
- C/C++: `gcc`, `g++`, `clang`, `clang++`, `lld`, `binutils`
- Systems: `rust`/`cargo` (edition 2024), `zig`, `go`
- Managed & dynamic: OpenJDK (`java`/`javac`), .NET SDK (CoreCLR and NativeAOT), SBCL, OCaml, `nodejs` (V8), Bun, Deno, TypeScript (`tsc`), `python3`, `pypy3`, `luajit`, `lua`, `ruby`
- Live-code comparison: Erlang/BEAM (`erl`/`erlc`)
- Java Native Image: checksum-pinned GraalVM CE 25.0.2 (`GRAALVM_HOME`) and
  Oracle GraalVM 25.0.2 (`GRAALVM_G1_HOME`)
- Java HTTP comparison: checksum-pinned Netty 4.1.68.Final at `/opt/netty-all.jar`
- Pinned *Are We Fast Yet?* checkout pre-cloned at `/opt/awfy` (`AWFY_CHECKOUT=/opt/awfy`)

Add new runtimes and SDKs to `bench/docker/Dockerfile` so they are available
for container tests and timed runs.

The Node.js 26.14.0 Havlak allocation profiler has intermittently exited with
SIGSEGV. A symbolized core shows V8's allocation tracker reading a JavaScript
frame while deoptimization materializes an object. The profile therefore runs
with `--disable-optimizing-compilers`, which leaves the baseline compiler on;
its allocation counts can differ from the normally optimized timed process.
Direct `havlak.js --profile` invocations must pass that flag before the script.

## Commands

For iterating on one compiler or runtime change before these suites, use the
[short checked Zorn/C comparison](../README.md#short-loop-one-checked-case-against-c).

```sh
# Build (or rebuild after editing Dockerfile) the shared image
./bench/docker/run.sh build

# Build zorn inside the container and run ALL cross-language tests (0 skips)
./bench/docker/run.sh test

# Select an allowed CPU for the examples below (5 is only an example)
taskset -pc $$

# Run the full cross-language kernel benchmark on pinned CPU 5 (all languages incl. Java & Zig)
./bench/docker/run.sh --cpu 5 -- \
  python3 -IB bench/cross-language/run.py /opt/awfy --cpu 5

# Run AWFY Permute at 6, 7 and 8 elements, with zorn built by GCC and Clang, on pinned CPU 5
./bench/docker/run.sh --cpu 5 -- \
  python3 -IB bench/cross-language/run.py /opt/awfy --cpu 5 --workload permute --sweep

# Compare HotSpot, GraalVM CE JIT, Serial/G1 Native Image and native zorn
./bench/docker/run.sh --cpu 5 -- \
  python3 -IB bench/cross-language/graal_bench.py /opt/awfy --cpu 5 > graal-run.json

# Run the AWFY Storage allocation benchmark across all 7 languages on pinned CPU 5
./bench/docker/run.sh --cpu 5 -- \
  python3 -IB bench/cross-language/storage_bench.py /opt/awfy --cpu 5

# Measure multi-module compiler and patch scaling with all five reference compilers
./bench/docker/run.sh --cpu 5 -- \
  python3 -IB bench/check_scaling.py --cpu 5 > compiler-scaling.json

# Measure mixed owned-state patches, restart, JVM HotSwap and BEAM loading
./bench/docker/run.sh --cpu 5 -- \
  python3 -IB bench/latency/owned_bench.py --runs 5 > owned-latency.json

# Run the AWFY Json parser comparison on pinned CPU 5
./bench/docker/run.sh --cpu 5 -- \
  python3 -IB bench/cross-language/json_bench.py /opt/awfy --cpu 5

# Run AWFY Towers with heap and arena implementations on pinned CPU 5
./bench/docker/run.sh --cpu 5 -- \
  python3 -IB bench/cross-language/towers_bench.py /opt/awfy --cpu 5

# Run AWFY List linked-list recursion and memory probes on pinned CPU 5
./bench/docker/run.sh --cpu 5 -- \
  python3 -IB bench/cross-language/list_bench.py /opt/awfy --cpu 5

# Run AWFY Richards with process-wide hardware branch counters
./bench/docker/run.sh --cpu 5 --pmu -- \
  python3 -IB bench/cross-language/richards_bench.py /opt/awfy --cpu 5 --branch-counters

# Run the AWFY CD collision detector at 100 and 250 aircraft on pinned CPU 5
./bench/docker/run.sh --cpu 5 -- \
  python3 -IB bench/cross-language/cd_bench.py /opt/awfy --cpu 5

# Run AWFY Havlak loop recognition with allocation profiles on pinned CPU 5
./bench/docker/run.sh --cpu 5 -- \
  python3 -IB bench/cross-language/havlak_bench.py /opt/awfy --cpu 5 > havlak-run.json

# Run AWFY DeltaBlue across problem sizes (100, 500, 1000) on pinned CPU 5
./bench/docker/run.sh --cpu 5 -- \
  python3 -IB bench/cross-language/deltablue_bench.py /opt/awfy --cpu 5

# Run graph and pathfinding comparisons with hardware cache and branch counters
./bench/docker/run.sh --cpu 5 --pmu -- \
  python3 -IB bench/cross-language/graph/graph_bench.py --cpu 5 --counters

# Run filter, group-by and hash-join queries over 1M and 10M rows with cache counters
./bench/docker/run.sh --cpu 5 --pmu -- \
  python3 -IB bench/cross-language/columnar/columnar_bench.py --cpu 5 --counters > columnar-run.json

# Run dense GEMM, FFT and software graphics across all ten implementations
./bench/docker/run.sh --cpu 5 -- \
  python3 -IB bench/cross-language/numeric/bench.py --cpu 5 --rounds 1 > numeric-run.json

# Run sustained HTTP/1.1 load and tail latency across all implementations
./bench/docker/run.sh --cpu 5 -- \
  python3 -IB bench/cross-language/http_load_bench.py --cpu 5 > http-load.json

# Open an interactive shell inside the container
./bench/docker/run.sh shell
```

```sh
# Run the sorting and binary-search matrix on a pinned CPU
./bench/docker/run.sh --cpu 5 -- \
  python3 -IB bench/cross-language/sort_bench.py --cpu 5
```

```sh
# Hashing, checksums and LZ4-style roundtrips across all ten languages
./bench/docker/run.sh --cpu 5 -- \
  python3 -IB bench/cross-language/bytes_bench.py --cpu 5
```

```sh
# Parse and serialize nested TOML, YAML, XML and S-expressions in seven languages
./bench/docker/run.sh --cpu 5 -- \
  python3 -IB bench/cross-language/structured_bench.py --cpu 5 > structured-report.json
```

```sh
# Cold startup, artifact/bundle size, and clean/incremental compile times (50 & 2,000 LOC)
./bench/docker/run.sh --cpu 5 -- \
  python3 -IB bench/cross-language/startup_size_compile_bench.py --cpu 5 > startup-size-compile.json
```

```sh
# Process spawn/wait, pipe streaming, poll fan-in and Unix RPC across six implementations
./bench/docker/run.sh --cpu 5 -- \
  python3 -IB bench/cross-language/sysio_bench.py --cpu 5 > sysio.json
```

```sh
# B+ tree key-value engine, WAL group commit and recovery replay, with the WAL on a host filesystem
mkdir -p "$HOME/btree-io"
./bench/docker/run.sh --cpu 5 --io-dir "$HOME/btree-io" -- \
  python3 -IB bench/cross-language/btree_bench.py --cpu 5 > btree.json
```

## Native portability image

Use `run.sh --portable` on x86-64 or ARM64 Linux for the steady-state and AWFY
kernel benchmarks. The portable Debian image installs GCC, Clang, C++, Rust,
Zig, Go, OpenJDK, Node.js, TypeScript and CPython on both architectures. It
builds the verified C fixture emitter in the container before timing. The
full Arch image handles `run.sh test` and the broader adapter suite on x86-64.

See the [history and portability commands](../README.md#benchmark-history-and-native-arm64-measurements)
to capture, publish and compare the measurements.

```sh
# Strict binary record codec and WebSocket framing comparisons
./bench/docker/run.sh --cpu 5 -- \
  python3 -IB bench/cross-language/wire_bench.py --cpu 5 > wire-report.json
```
