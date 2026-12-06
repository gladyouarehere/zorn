# Cross-language kernel benchmarks

These are three workloads from [Are We Fast Yet? at the measured revision](https://github.com/smarr/are-we-fast-yet/tree/715573ac44d59a449eea593ceb3709fcb6b0cbf1). The upstream C++ and Python kernels come unmodified from that checkout. The agentlang, Rust and Zig ports, the matched-layout C++ reference adapter, and the [source notices](AWFY-LICENSE.md) are in this directory.

| One measured invocation | Input | Verified result |
|---|---|---:|
| Sieve of Eratosthenes | 5,000 flags, mark multiples starting at twice each prime | 669 primes |
| Eight queens | Ten fresh boards, row-ordered backtracking to the first solution | All ten solved |
| Mandelbrot | 130 × 130 pixels, up to 50 iterations per point, pad each final byte | Byte sum 232,154 |

## Reference run

Median microseconds per complete invocation on 6 December 2026. CPU 5 of an Intel Core Ultra 7 255H was pinned throughout. The laptop reported AC power, the `performance` platform profile, the `powersave` governor, and the `performance` energy preference before and after timing. Tools: GCC/G++ 16.2.1, Clang 23.1.5, Rust 1.100.1, and CPython 3.14.10. The full record includes all 216 samples (12 balanced forward/reverse rounds across 6 implementations), execution order, source digests, and compiler settings. [Raw measurements](reference-run.json)

This historical run predates the Zig ports. New runs report Zig ReleaseSafe and ReleaseFast separately.

| Workload | agentlang (gcc) | agentlang (clang) | C++ (upstream) | C++ (matched) | Rust | Python | agentlang (gcc) / C++ (matched) |
|---|---:|---:|---:|---:|---:|---:|---:|
| Sieve | 6.55 | 7.54 | 4.53 | 4.47 | 5.76 | 419.45 | 1.46× |
| Queens | 9.29 | 8.26 | 6.89 | 7.53 | 6.80 | 517.90 | 1.23× |
| Mandelbrot | 1,691.79 | 2,035.22 | 1,677.76 | 1,678.77 | 1,672.02 | 45,702.53 | 1.01× |

Key observations from this run:
- **Mandelbrot**: `agentlang (gcc)` is within 0.8% of `C++ (matched)` and 1.2% of `Rust`, while `agentlang (clang)` is 21% slower than GCC.
- **Sieve**: `agentlang (gcc)` is 1.46× `C++ (matched)` and 1.14× `Rust`; `agentlang (clang)` is 1.69× `C++ (matched)`.
- **Queens**: `agentlang (clang)` is 1.10× `C++ (matched)` and 1.21× `Rust`; `agentlang (gcc)` is 1.23× `C++ (matched)` and 1.35× `C++ (upstream)` (where G++ 16 self-inlines recursive `Queens::place_queen` under `-fvisibility=hidden`).

Each row describes its named workload and machine profile, not a universal language ratio.

## Reproduce the comparison

Run from the repository root on Linux with GCC, G++, Clang (optional), Rust, Zig, Python, and Git installed. The Zig ports have been checked with Zig 0.17.0. Select a CPU in the current process's affinity mask.

```sh
git clone https://github.com/smarr/are-we-fast-yet.git /tmp/are-we-fast-yet
git -C /tmp/are-we-fast-yet checkout --detach 715573ac44d59a449eea593ceb3709fcb6b0cbf1
cargo build --manifest-path compiler/Cargo.toml --release --locked -p al-cli --bin agentlang
python3 -IB bench/cross-language/run.py /tmp/are-we-fast-yet --cpu 5 > run.json
```

The runner builds before timing and rotates all implementations over balanced forward/reverse rounds (default: 16 rounds when Clang is present). Every sample starts a fresh process, validates one invocation, and warms up before timing (native batches: 128 warmup / 2,048 timed sieves, 64 / 1,024 sets of ten queen solves, 4 / 8 Mandelbrot images; Python batches: 4 / 32 sieves, 4 / 32 queens, 2 / 4 images). Startup, compilation, loading, and the first validation fall outside the timer. The result is checked again after the batch. The JSON includes the Zig version, target and compiler flags, source digests, and separate samples for both modes.

## Fairness and anti-cheating controls

- **Visibility and linkage parity:** C++ shared objects (`C++ (upstream)` and `C++ (matched)`) compile with `-O2 -ffp-contract=off -fPIC -shared -fvisibility=hidden` (matching agentlang's hidden visibility so recursive C++ calls do not pay `@plt` overhead). Rust compiles with `-C opt-level=2 -C relocation-model=pic --crate-type=staticlib` and links statically into its reference DSO. Zig compiles with `-target native -mcpu baseline -fPIC -fcompiler-rt` in both ReleaseSafe and ReleaseFast, then links statically into the same hidden-visibility adapter; its archive symbols are hidden with `--exclude-libs,ALL`.
- **Layout parity:** `C++ (upstream)` preserves unmodified AWFY C++ (`std::any`, by-value `std::array<bool, 5000>` in Sieve, and per-solve `new[]`/`delete[]` in Queens). `C++ (matched)`, Rust and Zig use the same inline stack structures and direct `uint64_t` checksum return as agentlang.
- **Dead-store prevention:** The Queens ports and `C++ (matched)` verify every written `queen_rows[0..8]` entry (`>= 0` and column sum `== 28`) on every solve; Rust, Zig and `C++ (matched)` additionally use optimization barriers around the board reset and solve.
- **Safety:** Both agentlang variants run through guarded cell entry with bounds checks, integer overflow checks, stack checks, and safepoints enabled. Zig ReleaseSafe enables runtime safety checks; ReleaseFast disables them. Differences between these modes also include compiler optimization effects, so they do not isolate an exact cost of agentlang's checks or guard. The separate [steady-state ablation](../steady/NOTES.md#variants-attributing-the-overhead) measures individual agentlang check variants.
