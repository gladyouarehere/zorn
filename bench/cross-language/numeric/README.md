# Dense numeric and software graphics benchmarks

This suite compares agentlang built with GCC and Clang, C, C++, Rust, Go, Zig,
Java, Node.js and Python. It measures four scalar, single-threaded workloads:

* f64 GEMM at 64, 128, 256 and 512 square, with row-major matrices and the
  `i, k, j` loop order. The inner loop updates independent output elements,
  permitting SIMD without reassociating floating-point sums. The matrices are
  deterministic, small signed integers divided by 16.
* A forward, unnormalized, in-place 65,536-point radix-2 Cooley–Tukey complex
  FFT with bit reversal. The input is deterministic and twiddle constants are
  prepared once outside the clock.
* A 512×512 orthographic, lit sphere raytracer producing RGBA bytes.
* A 512×512 RGBA triangle rasterizer, drawing 16 deterministic overlapping
  triangles in order with inclusive integer edge tests.

Choose an available CPU (5 is an example) and run from the repository root:

```sh
bench/docker/run.sh test
bench/docker/run.sh --cpu 5 -- \
  python3 -IB bench/cross-language/numeric/bench.py --cpu 5 --rounds 1 > numeric-run.json
```

The report is emitted only after all implementations and samples validate. It
records each elapsed time, the median and its ratio to C, execution order,
compiler versions and flags, generated bundle identities, source and fixture
hashes, and machine conditions. The default is two rounds; additional rounds
rotate the order. The first call in a fresh process is measured, including
JIT compilation that occurs during the kernel. These are **cold kernel**
measurements, not established Java or V8 steady-state comparisons.

## Validation and timing

Inputs and memory are prepared before the clock. Only the complete kernel is
timed; agentlang also includes guarded cell dispatch. Results are written and
checked afterward for every run. GEMM compares **every element** with an exact
integer dot-product oracle and reports Frobenius and error norms. The FFT
checks Parseval energy and seven independently computed direct DFT bins with
bounded absolute and relative tolerances. The framebuffers are compared in
full via fixed SHA-256 digests, including alpha. `oracle.py` independently
renders the scenes pixel by pixel; unit tests reproduce both full-size digests
and prove that changed bytes are rejected. The small test sizes (16/64 GEMM,
64 FFT and 32×32 frames) also exercise every port in the container suite.

The C and C++ baselines compile the same scalar source at `-O2` with
`-ffp-contract=off`. Agentlang's generated C uses that flag as recorded in
its manifests. Rust disables FMA and passes LLVM's `--fp-contract=off`;
Zig uses strict float mode and a baseline CPU; Go explicitly rounds products
and uses `GOAMD64=v1`. Java, Node.js and Python use their normal IEEE-754
semantics without explicit fused operations. The C launcher used by Rust and
Zig has the same contraction-disabled flags. No fast-math options are used.
All programs use the same binary fixtures and row-major result order.
The binary fixture and output format is little-endian; the runner rejects
containers with a different byte order.

For reproducibility, `A[i,k] = ((17*i + 13*k) % 31 - 15) / 16` and
`B[k,j] = ((19*j + 7*k) % 29 - 14) / 16`. FFT input element `i` has real
part `((17*i) % 251 - 125) / 128` and imaginary part
`((29*i) % 241 - 120) / 128`. The pixel coordinates, sphere lighting,
triangle vertices, color rules, and complete digest values are in the
independent `oracle.py` and `bench.py`.

Agentlang uses checked `Seq` indexing and safepoints while native baselines use
contiguous arrays. The measurements expose their combined effects; they do not
by themselves attribute a slowdown to a particular check or prove that a
compiler did or did not vectorize. No disk I/O or result hashing is timed.
