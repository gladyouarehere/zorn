# Jacobi diffusion and Barnes–Hut gravity

This suite compares Zorn (built with GCC and Clang), C, C++, Rust, Go, Zig,
Java, Node.js and CPython. It measures two single-threaded f64 workloads:

* A 512×512 grid with zero boundary conditions and 200 Jacobi steps. Each
  interior output is one quarter of the north, south, east and west inputs.
* Three steps of 2D softened gravitational dynamics for 10,000 bodies. Each
  step builds a Barnes–Hut quadtree, evaluates forces, updates all velocities,
  then advances all positions. Zorn stores the tree in `Arena<Node>` and uses
  `Handle<Node>` for child links. The other implementations use their native
  node storage and allocation.

Use a CPU from `taskset -pc $$` (0 is only an example):

```sh
bench/docker/run.sh test
bench/docker/run.sh --cpu 0 -- \
  python3 -IB bench/cross-language/physics/bench.py --cpu 0 --rounds 10 > physics-run.json
```

The report is emitted only after every sample passes verification. It records
elapsed times, ratios to C, execution order, tool versions, flags, source and
fixture hashes, bundle identities and machine conditions. Ten rounds give
each implementation every execution position once; use `--rounds 1` for a
quick correctness check. Each sample starts a fresh process, so the first
kernel invocation includes JIT compilation and any garbage collections during
that kernel. These measurements do not represent warmed-up JIT performance.
Fixture construction and output inspection are excluded; tree allocation,
tree destruction/collection if it occurs during the kernel, and guarded cell
dispatch are included. Managed language garbage collection may occur at a
different time from native tree destruction.

## Inputs and verification

The grid starts with `sin(pi*x/(N-1))*sin(pi*y/(N-1))` in the interior.
Its discrete Laplacian eigenvalue gives the independent closed-form result:
the initial value multiplied by `cos(pi/(N-1))**200`. Every output element
and the analytic L2 norm `(N-1)/2 * cos(pi/(N-1))**200` are checked.

Body `i` starts at `x=((73*i+19)%10007+0.5)/10007`,
`y=((7919*i+127)%10009+0.5)/10009`, with zero velocity and mass
`(8+i%7)/(8*N)`. Tree bounds are `[0,1)²`, children are visited in order
southwest, southeast, northwest, northeast, and each leaf contains one body.
For an internal node, its center of mass is used only if it does not contain
the target and `width² < 0.25 * distance²` (opening angle 0.5). Pair forces
use `distance² + 0.0001` softening and a timestep of `0.0001`; every tree is
rebuilt before the next step. This fixed fixture has distinct coordinates and
remains inside the root square.

An independently written Python oracle constructs each tree by recursively
partitioning a complete set of bodies, instead of inserting bodies one by one.
It checks every final position and velocity and the final **kinetic** energy
for every port. Values must be finite and differ by no more than `2e-12 +
2e-10*abs(expected)`. The tests also compare the tree's small-system force
against an independent direct all-pairs calculation, verify an exact two-body
trajectory, and check that corrupted or missing outputs fail. This energy is
not total gravitational energy; the approximation and explicit integrator do
not conserve it exactly.

C and C++ compile at `-O2 -ffp-contract=off`, and Zorn bundle manifests are
checked for the same contraction flag. Rust disables FMA and LLVM contraction,
Zig uses strict float mode and a baseline CPU, and Go uses `GOAMD64=v1` and
explicit product rounding. No fast-math options are used. The C launcher used
by Rust and Zig has the same contraction-disabled flags. Java, Node.js and
Python use their ordinary binary64 operations. Inputs and outputs are
little-endian; the runner rejects a different byte order.
