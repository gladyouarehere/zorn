# Sieve, Queens and Mandelbrot gap attribution

The checked kernels, references and private diagnostic builds ran in the shared benchmark container on CPU 5 of an Intel Core Ultra 7 255H with GCC/G++ 16.2.1, Clang 23.1.5 and Rust 1.100.1. CPU 5 is the performance core used for the historical comparison. The host was shared. The raw kernel run records each batch, its position in the run order, the two checksums and five hardware counters. Word-count used CPU 4 on the same host and image. [Historical comparison](../README.md#historical-reference-run) · [Raw kernel run](attribution.json) · [Word-count run](word-count-attribution.json)

## Measurement boundaries

- The agentlang baseline loads the binary produced by `agentlang build` and calls it through `al_guard_run`. The reference adapter calls the C++ or Rust kernel directly. Initialization, warmup and the two checksum reads sit outside the timers. Each size uses the independent sweep oracle, which also counts workload units. Each build appears in every run position twice, once in each direction. Every batch starts a fresh process and checks the oracle before warming up and after timing. [Sweep oracle](../sweep.py)
- The C++ upstream build keeps AWFY's algorithms and storage. Sieve and Queens use upstream headers with only their fixed size constants specialized. Mandelbrot uses the original upstream verifier at its four published sizes. The matched C++ and Rust builds take the size from the harness and keep the existing matched layout and observable Queens board stores. Upstream Queens also measures its own per-board allocations and optimizer-visible stores. C++ matched with Clang gives a same-backend comparison for agentlang with Clang.
- The private variants independently omit fixed-array bounds, integer arithmetic overflow, all generated safepoint polls, loop polls only, or stack checks. The overflow variant retains checked casts and shift counts. Queens also isolates the initializer polls, the getter's combined entry checks, and setter and getter inlining with checks intact. The four-class combination measures interaction among the check removals. Only the test harness loads these temporary diagnostic objects on the verified inputs.
- Linux `perf_event_open` counts the user-mode cell thread over the timed batch. CPU 5 uses the `cpu_core` PMU. Each recorded counter is `[value, enabled_ns, running_ns]` in the order named in `pmu.events`. For a per-invocation count, scale the raw value by `enabled_ns / running_ns` and divide by the batch size. `null` identifies an unavailable or unscheduled counter and `counter_open_errno` distinguishes open failures. Wall time includes descheduling.

## Baselines across sizes

Median microseconds per invocation. Queens invokes the search for ten boards and Mandelbrot renders one full image.

| Kernel | Input | Checksum | agentlang GCC | agentlang Clang | C++ upstream | C++ matched | C++ matched Clang | Rust |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| Sieve | 5,000 | 669 | 42.214 | 42.760 | 21.167 | 21.374 | 26.680 | 36.881 |
| Sieve | 50,000 | 5,133 | 479.931 | 504.934 | 227.731 | 223.906 | 266.474 | 315.916 |
| Sieve | 500,000 | 41,538 | 6,479.048 | 7,364.805 | 4,128.129 | 4,017.124 | 4,379.661 | 4,758.991 |
| Sieve | 1,000,000 | 78,498 | 21,748.545 | 21,522.433 | 11,087.050 | 10,667.084 | 11,121.910 | 11,924.046 |
| Queens | 4 | 1 | 1.383 | 1.745 | 1.069 | 0.710 | 0.738 | 0.698 |
| Queens | 8 | 1 | 24.561 | 26.920 | 15.982 | 17.235 | 16.557 | 15.997 |
| Queens | 10 | 1 | 15.998 | 17.462 | 11.649 | 12.222 | 10.891 | 10.281 |
| Queens | 12 | 1 | 77.121 | 78.760 | 56.423 | 59.054 | 48.581 | 46.892 |
| Mandelbrot | 130 | 232,154 | 1,872.161 | 2,247.822 | 1,859.222 | 1,861.954 | 1,849.904 | 1,867.247 |
| Mandelbrot | 220 | 639,352 | 8,116.177 | 10,148.976 | 8,146.154 | 7,993.965 | 8,211.917 | 8,097.281 |
| Mandelbrot | 500 | 3,233,055 | 55,368.130 | 64,114.907 | 51,404.005 | 52,000.112 | 54,042.863 | 54,033.181 |
| Mandelbrot | 1,000 | 12,761,391 | 236,720.470 | 234,543.650 | 214,025.397 | 224,968.723 | 231,118.399 | 212,998.872 |

## Ablation effects

Each value is the median within-round percentage saved against the same compiler's checked baseline, `100 × (checked − variant) / checked`. Negative values mean the variant was slower. These are compiler-dependent effects of removing or changing one feature. They include changes to instruction scheduling, register allocation and branch layout. The effects overlap, so adding them would double-count some of the gap.

| Kernel | Input | Compiler | Fixed-array bounds | Arithmetic overflow | All safepoints | Loop polls | Stack checks | Combined |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| Sieve | 5,000 | gcc | +15.3 | +25.8 | +0.6 | -5.6 | -1.6 | +45.0 |
| Sieve | 5,000 | clang | +20.0 | +20.7 | +2.1 | +1.7 | -0.5 | +33.8 |
| Sieve | 50,000 | gcc | +9.7 | +19.9 | -3.8 | -4.1 | -3.0 | +35.7 |
| Sieve | 50,000 | clang | +16.5 | +16.6 | +1.5 | -0.3 | +4.0 | +22.8 |
| Sieve | 500,000 | gcc | +7.5 | +11.9 | -1.3 | +1.5 | +0.6 | +20.2 |
| Sieve | 500,000 | clang | +7.3 | +6.0 | -2.0 | -2.2 | -0.4 | +14.1 |
| Sieve | 1,000,000 | gcc | +9.8 | +11.0 | +3.5 | +1.0 | +1.7 | +22.1 |
| Sieve | 1,000,000 | clang | +6.4 | +5.8 | -2.3 | -3.3 | +3.0 | +15.9 |
| Queens | 4 | gcc | -0.1 | -0.9 | +5.8 | -4.3 | -0.5 | +30.1 |
| Queens | 4 | clang | +6.2 | +11.0 | +19.6 | +5.1 | +6.6 | +45.5 |
| Queens | 8 | gcc | +0.2 | +0.2 | +7.0 | -0.2 | +1.0 | +21.7 |
| Queens | 8 | clang | +8.7 | +14.3 | +20.2 | +8.9 | +9.1 | +39.7 |
| Queens | 10 | gcc | -1.1 | +0.3 | +8.3 | +0.8 | +2.6 | +19.8 |
| Queens | 10 | clang | +10.3 | +15.6 | +18.3 | +8.6 | +8.4 | +37.7 |
| Queens | 12 | gcc | +3.6 | +1.7 | +7.1 | -0.2 | +3.2 | +19.1 |
| Queens | 12 | clang | +10.6 | +15.2 | +14.3 | +8.3 | +10.1 | +31.9 |
| Mandelbrot | 130 | gcc | — | +0.1 | +0.3 | -0.3 | +0.1 | -0.1 |
| Mandelbrot | 130 | clang | — | +7.2 | +16.2 | +16.5 | +5.4 | +16.4 |
| Mandelbrot | 220 | gcc | — | -0.1 | +0.4 | +0.1 | -0.8 | -1.3 |
| Mandelbrot | 220 | clang | — | +7.5 | +16.4 | +18.5 | +6.2 | +16.2 |
| Mandelbrot | 500 | gcc | — | +0.8 | -0.7 | +3.4 | +3.9 | +3.3 |
| Mandelbrot | 500 | clang | — | +7.7 | +15.2 | +18.7 | +7.0 | +15.7 |
| Mandelbrot | 1,000 | gcc | — | -0.1 | -0.3 | +0.1 | 0.0 | +0.1 |
| Mandelbrot | 1,000 | clang | — | +7.6 | +15.8 | +16.2 | +4.7 | +15.4 |

### Share of the matched C++ gap

At the historical input sizes, divide the median within-round nanoseconds saved by the median within-round gap to matched C++ from the same compiler family. The entries are percentages. A dash marks an inapplicable bounds ablation or a baseline gap below 2%, where the ratio is unstable.

| Kernel | Compiler | Fixed-array bounds | Arithmetic overflow | All safepoints | Loop polls | Stack checks | Combined |
| --- | --- | --- | --- | --- | --- | --- | --- |
| Sieve | gcc | +31 | +54 | +1 | -13 | -3 | +87 |
| Sieve | clang | +52 | +54 | +5 | +4 | -1 | +88 |
| Queens | gcc | +1 | +1 | +24 | -1 | +4 | +74 |
| Queens | clang | +22 | +37 | +51 | +23 | +24 | +100 |
| Mandelbrot | gcc | — | — | — | — | — | — |
| Mandelbrot | clang | — | +44 | +94 | +94 | +32 | +96 |

### Inlining and other targeted changes

The table uses the same paired percentage of baseline time saved as the first ablation table. Upstream recursion and Rust bounds use their own checked or upstream reference as the baseline.

| Kernel | Diagnostic change | Default input saved (%) | Range across inputs (%) |
| --- | --- | --- | --- |
| Sieve | Remove Rust bounds | +8.2 | +4.0 to +8.2 |
| Queens | Prevent upstream recursive inlining | -13.5 | -13.5 to -7.4 |
| Queens | gcc omit repeat polls | +0.9 | -0.4 to +2.5 |
| Queens | gcc omit getter entry checks | +5.8 | +5.8 to +8.3 |
| Queens | gcc force setter inline | +8.1 | +6.3 to +10.9 |
| Queens | gcc force getter out of line | -34.7 | -39.5 to -15.5 |
| Queens | clang omit repeat polls | +0.1 | 0.0 to +1.1 |
| Queens | clang omit getter entry checks | +7.4 | -0.9 to +7.4 |
| Queens | clang force setter inline | +18.2 | +15.4 to +18.4 |
| Queens | clang force getter out of line | -66.7 | -85.0 to -35.1 |
| Mandelbrot | gcc explicit escape break | -0.6 | -0.6 to +2.2 |
| Mandelbrot | gcc checked subtraction compare | -0.6 | -0.6 to +2.0 |
| Mandelbrot | clang explicit escape break | +17.1 | +14.6 to +17.1 |
| Mandelbrot | clang checked subtraction compare | -13.6 | -14.3 to -11.5 |

## Hardware counters at the historical input sizes

Median scaled counts per invocation. These include the timed dispatch and guard work for agentlang and the direct adapter call for the references. The raw file contains counts for every build and input.

| Kernel | Build | Cycles | Instructions | Branches | Branch misses | Cache misses |
| --- | --- | --- | --- | --- | --- | --- |
| Sieve | C++/matched | 19,213 | 83,702 | 21,749 | 39 | 0 |
| Sieve | Rust | 32,152 | 166,643 | 37,817 | 145 | 0 |
| Sieve | Rust/no_bounds | 30,059 | 104,139 | 26,748 | 136 | 0 |
| Sieve | agentlang/gcc | 36,494 | 242,476 | 89,646 | 65 | 0 |
| Sieve | agentlang/gcc/no_overflow | 27,023 | 176,561 | 51,214 | 30 | 0 |
| Sieve | agentlang/gcc/no_bounds | 31,028 | 177,471 | 64,272 | 94 | 0 |
| Sieve | agentlang/clang | 37,077 | 219,158 | 85,557 | 28 | 0 |
| Sieve | agentlang/clang/no_measured_checks | 25,286 | 145,437 | 40,783 | 39 | 0 |
| Queens | C++/upstream | 27,737 | 106,289 | 25,348 | 9 | 0 |
| Queens | C++/upstream-noinline | 31,834 | 123,810 | 28,706 | 11 | 0 |
| Queens | C++/matched | 30,685 | 118,551 | 29,055 | 12 | 0 |
| Queens | Rust | 28,449 | 155,374 | 45,756 | 8 | 0 |
| Queens | agentlang/gcc | 43,285 | 300,342 | 85,758 | 9 | 0 |
| Queens | agentlang/gcc/no_getter_entry | 40,458 | 251,092 | 67,108 | 9 | 0 |
| Queens | agentlang/gcc/inline_setter | 39,256 | 232,922 | 74,858 | 9 | 0 |
| Queens | agentlang/clang | 47,324 | 390,509 | 108,127 | 11 | 0 |
| Queens | agentlang/clang/no_getter_entry | 43,836 | 344,599 | 89,627 | 7 | 0 |
| Queens | agentlang/clang/inline_setter | 38,662 | 311,259 | 87,457 | 8 | 0 |
| Mandelbrot | C++/matched-clang | 6,826,159 | 10,271,022 | 1,148,536 | 2,134 | 17 |
| Mandelbrot | agentlang/gcc | 6,847,674 | 10,499,613 | 1,770,837 | 2,162 | 7 |
| Mandelbrot | agentlang/clang | 8,197,790 | 13,963,016 | 1,824,031 | 6,499 | 6 |
| Mandelbrot | agentlang/clang/no_loop_polls | 6,850,269 | 10,297,668 | 1,165,636 | 1,854 | 7 |
| Mandelbrot | agentlang/clang/no_overflow | 7,604,380 | 13,831,843 | 1,756,430 | 2,923 | 6 |
| Mandelbrot | agentlang/clang/early_exit | 6,870,622 | 10,555,840 | 1,817,247 | 2,849 | 8 |

## What explains the gaps

### Sieve

The checked marking loop contains signed overflow checks for `k - 1` and `k + i`, the checked conversion of the index, and a comparison against the fixed array length. The earlier audit predated non-unit-stride strip-mining. For positive strides the current compiler emits `al_strip_end_i32` and polls between chunks of at most 4,096 iterations. The per-iteration poll remains in the fallback for nonpositive strides. The loop-poll ablation keeps the generated chunk bookkeeping.

At 5,000 flags, removing arithmetic overflow checks saved 25.8% with GCC and 20.7% with Clang. Removing fixed-array bounds checks saved 15.3% and 20.0%. Removing all generated polls saved 0.6% and 2.1%, and removing the stack checks slightly increased wall time. GCC retired about 242,500 instructions per checked invocation and about 133,600 after removing the four measured check classes together. That combined variant used about 20,389 cycles per invocation against 19,213 for matched G++. Checked casts, chunk bookkeeping and the guard call can still contribute to the residual. At 1,000,000 flags the paired overflow savings shrink to 11.0% and 5.8%, with bounds savings of 9.8% and 6.4%. Median cycles for the checked builds remain 28% and 24% above their respective matched references, while the much larger wall-time ratios reflect the shared host’s timing dispersion.

Rust's marking loop branches to a bounds failure path. Replacing just its two indexed accesses with unchecked accesses on these proven in-range inputs saved 8.2% paired time at 5,000 flags. It cut retired instructions from about 166,600 to 104,100, but the variant still used about 30,100 cycles compared with 19,200 for matched G++. The bounds branch explains part of the gap, and the compiled loop and layout account for additional differences.

### Queens

At size 8, agentlang took 24.56 µs with GCC and 26.92 µs with Clang. The matched C++ builds took 17.24 µs and 16.56 µs respectively, and upstream G++ and Rust each took about 16 µs. Preventing G++ from self-inlining upstream `Queens::place_queen` cost 13.5% paired wall time and raised median cycles from 27,738 to 31,834. The upstream adapter still allocates its boards and exposes fewer board stores to subsequent code. The upstream-to-matched difference also includes those choices.

Both C compilers inline `get_row_column` and emit its stack comparison and poll in the row-search loop. Suppressing that entry pair saved 5.8% with GCC and 7.4% with Clang. Both initially leave `set_row_column` out of line. Forcing it inline with checks present saved 8.1% and 18.2%, and retired about 67,400 and 79,300 fewer instructions per invocation. Forcing the getter out of line increased time by 34.7% and 66.7%. Those changes include the call itself and which checks and loads the compiler can fold or reuse with the helper in view.

The recursive function's entry poll and first row-loop poll are both present. The four constant array-fill polls in `solve` also survive as consecutive checks around the initialized stores. Removing only the repeat polls changed paired timing by 0.9% or less at size 8. The repeated checks in the candidate-row path dominate that part of the overhead.

### Mandelbrot

At 130 pixels, agentlang with GCC was 0.5% slower than matched G++ and 0.3% slower than Rust. Agentlang with Clang was 20.1% slower than agentlang with GCC and 21.5% slower than matched Clang C++. Removing loop polls from the GCC build retired about 1.85 million fewer instructions per image, while the median user cycles were nearly identical. The floating-point recurrence leaves room for the poll in that build.

Across all four sizes, the within-round Clang/GCC ratio was 1.18–1.21 for wall time and 1.19–1.20 for user cycles. At size 1,000 the unpaired wall medians reverse order, amid per-image ranges of 131–412 ms for GCC and 148–592 ms for Clang. The paired ratios and hardware counts are more stable on this shared host.

The Clang baseline carries `not_done` through the polled loop header. Its optimized IR has a boolean phi, an atomic load, and a `select` that combines the saved escape condition with `z < 50`. In `al_g_step` at `0x12c0`, the poll leads into `cmp 50`, `setb`, `and`, `cmp 1` and a branch. After the floating-point compare, `setbe` and `cmova` update the values taken through the unconditional back-edge. GCC branches on the floating-point result and uses a countdown. Clang does the same direct escape branch in matched C++, where there is no poll separating the floating-point compare from loop control. Both use the same scalar floating-point recurrence with contraction disabled.

With loop polls omitted, Clang branches directly on the floating-point result, retires about 3.67 million fewer instructions per image and consumes 16.4% fewer user cycles at size 130. In the source-shaped diagnostic, an explicit `break` after the checked increment also gives Clang a direct escape branch. The continuing path still polls, with the final visit to the header eliminated on an escaped pixel. This version saves 17.1% paired wall time at size 130 and removes most of the excess instructions while recording roughly the same branch count as the checked baseline. Overflow and stack ablations change timing while preserving most of the baseline instruction count. Their measured deltas include overlapping changes to the compiled loop's layout and scheduling.

A repeat at size 130 on efficiency core CPU 6 reproduced each compiler's disassembly from CPU 5. Clang retired 33.0% more instructions than GCC on both cores. The cycle penalty fell from 19.7% on CPU 5 to 1.1% on CPU 6. This core dependence also explains why the earlier CPU 6 study saw a much smaller wall-time gap. [CPU 6 raw run](mandelbrot-cpu6.json) · [Earlier codegen study](README.md)

### Word-count validation

The check-preserving unsigned-subtraction alternative spells the bound as `a < b` before subtracting instead of using the overflow builtin. This targets the `llvm.usub.with.overflow` seen outside the Mandelbrot escape recurrence. It keeps the trap site and error code. It slowed the Clang Mandelbrot build at size 130 by 13.6% in the paired comparison, so the subtractions do not explain the regression.

The production `examples/word-count` project ran with both helper forms and both compilers on a 1 MiB multilingual fixture with 10,000 distinct words. All 64 invocations matched the exact independently generated output digest. Each build also rejected truncated UTF-8 with exit status 1 and empty stdout. Median end-to-end wall times were 118.0 → 122.0 ms with GCC and 121.1 → 115.3 ms with Clang. The helper experiment used private binaries and exercised the application through the normal guarded host.


## Reproduction

The cross-language container suite passed 110 tests with zero skips. The steady benchmark passed its quick check with GCC and Clang, including guarded calls and snapshot cloning.

Choose CPUs from the invoking process's affinity mask. Use an existing writable directory for `$results_dir`. The runner emits generated C, disassembly and Clang LLVM IR under `/io-work/artifacts`. Raw samples use the fields listed in `sample_columns` and preserve actual order within each round.

```sh
bench/docker/run.sh --cpu 5 --pmu --io-dir "$results_dir" -- \
  python3 -IB bench/cross-language/codegen-study/attribute.py \
  --workload mandelbrot --workload queens --workload sieve \
  --output /io-work/attribution.json --artifacts /io-work/artifacts
bench/docker/run.sh --cpu 4 --io-dir "$results_dir" -- \
  python3 -IB bench/cross-language/codegen-study/verify_word_count.py \
  --output /io-work/word-count.json
bench/docker/run.sh test
```

The single-size CPU 6 cross-check uses the same runner with a shortened size list.

```sh
bench/docker/run.sh --cpu 6 --pmu --io-dir "$results_dir" -- python3 -IB -c '
import sys
sys.path.insert(0, "bench/cross-language/codegen-study")
import attribute
attribute.SIZES = {"mandelbrot": (130,)}
attribute.main()
' --output /io-work/mandelbrot-cpu6.json --artifacts /io-work/artifacts-cpu6
```
