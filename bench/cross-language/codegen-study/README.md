# Non-unit-stride loop and C compiler study

The compiler now treats a conservatively recognized monotone `while` as a counted loop. Ascending loops use the induction value to limit each chunk; descending loops use an iteration counter. A non-positive stride and every unrecognized body poll on each iteration. Checked arithmetic and indexing still execute. The interrupt probe and the conformance cases exercise the 4096-iteration boundary, both directions, invalid strides, integer extremes, overflow, bounds failures, and deadlines.

## Measurements

The data in [measurement.json](measurement.json) were collected on 7 December 2026 on an Intel Core Ultra 7 255H, CPU 6, in the shared Docker image (GCC 16.2.1, Clang 23.1.5). The whole container was pinned to one CPU, but the host was shared and the CPU was not isolated. The baseline was commit `367c308e88fc90959afe10d9807059b4de1bb206`; the candidate's generated-C hashes are in the data. Both compilers used the shipping `-O2`, C17, PIC, visibility, aliasing, floating-point, and warning flags. Each native sample validates the AWFY result before and after timing.

The kernel table is the median of 24 interleaved, rotated samples per compiler and revision. Sieve uses 2,048 steps per sample after 128 warmups; Mandelbrot uses eight after four warmups. Times are microseconds per step:

| Workload | GCC before | GCC after | Clang before | Clang after |
|---|---:|---:|---:|---:|
| Sieve, size 5,000 | 12.434 | 13.898 | 12.501 | 11.828 |
| Mandelbrot, size 130 | 2,388.839 | 2,386.764 | 2,412.226 | 2,414.271 |

Sieve improved by about 5% with Clang and regressed by about 12% with GCC in this paired run. Mandelbrot's generated C and disassembly are unchanged. The previously reported 20% Clang Mandelbrot gap did not reproduce here; these measurements do not establish its cause. Samples, conditions, and checksums are recorded rather than hiding the GCC tradeoff.

The full `bench/steady` runs used 21 samples per configuration. Their checked-cell medians, in microseconds per step, were:

| Workload | GCC before | GCC after | Clang before | Clang after |
|---|---:|---:|---:|---:|
| arith | 1,002.204 | 688.210 | 892.690 | 621.062 |
| particles | 462.059 | 382.942 | 338.791 | 326.208 |
| calls | 363.875 | 331.833 | 434.575 | 394.467 |
| arrays | 446.614 | 372.098 | 449.519 | 372.139 |
| matrix | 346.658 | 326.601 | 267.800 | 275.222 |

Every one of these ten GCC/Clang checked-cell disassemblies was identical before and after, apart from the `objdump` file-name header. The large timing changes, especially `arith`, therefore demonstrate substantial run-to-run noise, not an optimization of those workloads. All benchmark results and final checksums matched their references.

## Disassembly and LLVM IR

The following excerpts are from the Sieve `al_g_step` at `-O2`; the poll is the load from the context's poll field. The checked addition, overflow branch and array bounds branch remain in the marking loop:

```text
GCC before                         GCC after
1515  add ebx,r12d                 1525  add ebx,r12d
151e  jo  overflow_trap            152e  jo  overflow_trap
1524  mov eax,[rcx]   ; poll       1534  cmp ebx,r11d  ; chunk end
1528  je  next_iteration           1537  jg  14e0     ; next poll
```

Clang before loads the poll at `1460` and branches back to that load after the checked `add` at `148f`. Afterward it polls at `1490`, while the marking back-edge at `1529` returns to `1500` without a poll. Its checked `dec`, bounds comparison against `0x2000000`, checked `add`, and overflow branches remain. The `al_g_step` instruction counts were GCC 171 → 188 and Clang 249 → 266; the larger chunk setup and changed GCC branch layout are visible costs, so the removal of a poll alone does not ensure a speedup.

Mandelbrot's before/after `al_g_step` instruction counts were 216 for GCC and 273 for Clang, with identical per-compiler disassembly across revisions. Both used scalar `mulsd` and `divsd` in this build. The checked unsigned subtraction appears as `llvm.usub.with.overflow.i32` in Clang's optimized IR. No single helper or hint was established as the cause of the historical Mandelbrot result.

For `bench/steady`, the before/after `al_g_step` instruction counts were identical per compiler: arith 119/120, particles 218/250, calls 52/61, arrays 132/149 and matrix 225/288 (GCC/Clang). The complete checked-cell disassemblies were also identical. Counts are descriptive, not a proxy for elapsed time.

## Isolating the Clang helper cost

In a separate 12-round rotated baseline experiment, private copies of the generated C and runtime header were recompiled; the shipped header and checks were not modified. Replacing just signed subtraction's overflow builtin with its checked comparison-and-subtraction form changed Sieve from 10.280 to 7.293 µs with Clang, but from 10.054 to 12.884 µs with GCC. Replacing both signed addition and subtraction changed those medians to 7.275 µs and 8.003 µs respectively. This is a compiler-dependent interaction: switching subtraction alone is not a generally safe performance conclusion. In Clang IR, the baseline has `llvm.sadd.with.overflow.i32` for `k - 1` as well as `k + i`; the direct checked form exposes range facts that allow Clang to simplify surrounding checks. The experiment keeps a trap guard but has only the benchmark's oracle validation, so it is evidence for further helper work, not a change to the production runtime.

Neutralizing `AL_PRIVATE_UNLIKELY` in another baseline run made Sieve slower for both compilers (GCC 11.514 → 12.647 µs, Clang 11.589 → 12.100 µs) and Mandelbrot slower with Clang (2,286.343 → 2,396.071 µs). The available evidence does not support blaming that hint for the observed gap. These separate runs are not directly comparable to the paired table because frequency and load drifted.

## Reproduction

Build the baseline and candidate `agentlang` binaries **inside the same shared Docker image**, using separate linked worktrees, and copy them to an initially empty host directory as `agentlang-before` and `agentlang-after`. For each worktree, the wrapper can copy its container-built binary with `bench/docker/run.sh --io-dir "$results_dir" -- sh -c 'cp "$AGENTLANG" /io-work/agentlang-before'` (use `agentlang-after` for the candidate). Then, from the candidate worktree:

```sh
bench/docker/run.sh --cpu 6 --io-dir "$results_dir" -- python3 -IB bench/cross-language/codegen-study/compare.py
bench/docker/run.sh --cpu 6 --io-dir "$results_dir" -- python3 -IB bench/cross-language/codegen-study/diagnose.py before
bench/docker/run.sh --cpu 6 --io-dir "$results_dir" -- python3 -IB bench/cross-language/codegen-study/diagnose_helpers.py before
bench/docker/run.sh --cpu 6 --io-dir "$results_dir" -- sh -c 'BENCH_BUILD=/tmp/bench python3 -IB bench/steady/steady.py --agentlang /io-work/agentlang-after > /io-work/steady-after.json'
```

Choose a CPU available to the invoking process. The comparison script saves raw samples; the diagnosis scripts also save generated C, `objdump` output, and Clang LLVM IR under the mounted results directory. Temporary binaries and benchmark I/O remain on the container's tmpfs. For the steady disassembly, run `objdump -d -w -Mintel` on `/tmp/bench/steady/{gcc,clang}/cells/<workload>/checked/cell.so` in the same container before it exits. Run once with each binary. The complete cross-language adapter suite is `bench/docker/run.sh test`.
