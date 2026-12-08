# Deterministic game search and cellular automata

This suite compares Zorn (generated C compiled by GCC and Clang), C, C++,
Rust, Go, Zig, Java, Node.js and Python. Each port runs the same two fixed
Connect Four positions and the same bit-parallel Life grid. The C and C++
entries compile the same C-compatible kernel with their respective compilers.
The Zorn Monte Carlo tree stores nodes in `Arena<Node>` and uses handles for
parent and child links; the other ports use indexed, growable or preallocated
trees. No host code implements a measured Zorn kernel.

From the repository root, choose an allowed CPU and run:

```sh
bench/docker/run.sh test
bench/docker/run.sh --cpu 5 -- python3 -IB bench/cross-language/game/runner.py --cpu 5 --rounds 1 > game-run.json
```

The default run searches both fixtures to depth 8, performs 4,096 MCTS
simulations per fixture, and evolves a **1024 × 1024 grid for 200 generations**.
The CPU number above is an example; check `taskset -pc $$` for allowed CPUs.
Use `--rounds` for repeated samples. One round is a correctness and measurement
smoke run, not a basis for a statistical performance claim.

## Workloads and verification

- Connect Four uses a seven-column, six-row board. The starting move sequences
  are `[3,2,3,2,4,1,4,1]` and `[3,3,2,4,2,4]`, with column 0 at the left.
  A 64-bit bitboard uses seven bits per column, including one sentinel bit.
  Negamax searches each root move with a full alpha-beta window, in ascending
  column order. A win at a node with `d` plies remaining scores `100+d`; a draw
  or unresolved depth limit scores zero. The first move wins ties. The runner
  compares **all seven depth-limited root scores**, the best move and the exact
  number of searched nodes against a separate scalar-board implementation.
- MCTS uses the same positions and alternates players. Each iteration expands
  the first legal unexpanded move, then makes seeded random moves until a win
  or draw. A root win earns two points, a draw one and a loss zero. Once fully
  expanded, selection maximizes `floor(gain*1000000/visits) +
  floor(parent_visits*1000000/visits)`, where `gain` is the child's root points
  on the root player's turn and `2*visits-points` on the opponent's turn.
  Ties favor the lowest column. This is a fixed-point exploration policy, not
  the logarithmic UCT formula. The selected root move is the most visited,
  again breaking ties by column. The runner checks that move, the allocated
  node count and every root child's visits and points against the separate
  scalar-board tree, including the same LCG seed and rollout choices.
- Life starts with one successive LCG value per 32 horizontal cells, seed
  `0x12345678` and recurrence `state = state*1664525 + 1013904223 (mod 2^32)`.
  It applies B3/S23 with permanently dead cells beyond the grid, using packed
  32-bit words and bit-sliced neighbor counts. The complete final grid is
  serialized in row order, least-significant bit first within each byte. The
  runner verifies its length and SHA-256 using an independent row-wide integer
  oracle; tests check that oracle against an elementary scalar grid. The
  default final grid digest is
  `7d15742cc3cadc3df4191055a0e769387fa94d0119b720bd490ca8dbbff94708`.

## Measurement

C, C++ and Rust use optimization level 2, matching the generated-C build; Zig
uses ReleaseFast and Go uses its standard build. Compiler flags are recorded.
The report records the source hashes, compiler/runtime versions, revision,
Zorn bundle identities, CPU and raw elapsed times. Each timed interval covers
kernel initialization, search or grid evolution, and its temporary allocation;
process startup, result serialization, SHA-256 and oracle verification are
outside that interval. Zorn's guarded entry invocation is timed inside its host.
For odd generation counts it copies the final packed grid once before returning;
the default 200-generation workload needs no such copy.
The other native entries use a common C launcher, while Go, Java, Node.js and
Python time their own kernel. Each sample starts a new process; managed-runtime
JITs are therefore cold. Timings include any JIT work performed during the
kernel and any collection during execution. Exact results are validated before
the runner accepts a sample.

The alpha-beta rate is searched nodes per second, including the root and
horizon leaves. MCTS reports logical tree nodes per second and simulations per second;
terminal-node revisits mean these need not be the same. A node count is not a
count of calls to the operating system allocator. Life's
rate is the number of logical cells updated (`size² × generations`) per second,
not the number of scalar CPU instructions. The bit-parallel algorithm updates
32 cells per word. Wall-clock rates are sensitive to competing work, CPU
frequency and memory conditions; use a quiet machine and multiple rounds for
comparisons.
