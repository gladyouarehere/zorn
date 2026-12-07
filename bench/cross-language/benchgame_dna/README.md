# Binary trees, FASTA, and reverse complement

This suite compares agentlang, C, C++, Rust, Zig, Go, Node.js (V8), Python,
and Java with G1GC, ZGC, and SerialGC. It builds every implementation in the
same [benchmark container](../../docker/README.md); a missing toolchain or
failed check is an error. For example, choose an available CPU from
`taskset -pc $$`:

```sh
bench/docker/run.sh test
bench/docker/run.sh --cpu 5 -- python3 -IB bench/cross-language/benchgame_dna_bench.py \
  --cpu 5 --rounds 1 > dna-run.json
```

The default run covers tree depths 12 through 18 and FASTA and reverse
complement with exactly 1 MiB and 25 MiB of DNA bases. `--depths`, `--sizes`,
`--workloads`, and `--rounds` select a subset or increase repetitions; see
`--help`. A round starts a fresh process for every implementation and case.
Language order rotates between cases and rounds.

## Workloads and verification

A depth-*d* tree is a complete binary tree with `2^(d+1)-1` nodes. Each case
first allocates, checks, and releases a stretch tree of depth `d+1`. It then
retains a depth-*d* tree while building and releasing `2^(18-d)` short-lived
trees of that depth, and checks the retained tree again at the end. Each node
is allocated bottom-up and linked, every tree is traversed, and every checksum
is written and verified. The short-lived node count stays roughly constant
across depths. This controlled sweep runs each depth separately; the full
[Benchmarks Game binary-trees driver](https://benchmarksgame-team.pages.debian.net/benchmarksgame/description/binarytrees.html)
also runs smaller depths within each invocation.

Agentlang uses `Arena<Node>` and `Handle<Node>`; the retained tree has its own
domain and each stretch or short-lived tree uses a fresh arena and domain,
released before the next tree. The host checks that domain allocation bytes
return to their starting value after each temporary tree step. C, C++, Rust,
and Zig individually free their allocated nodes; Go, Java, Node.js, and Python
use their normal memory management. There is no application-level node pool
or reuse between trees. The collector may reclaim storage during a
managed-language run.

FASTA follows the [Benchmarks Game definition](https://benchmarksgame-team.pages.debian.net/benchmarksgame/description/fasta.html):
ALU repeats, IUB ambiguity codes, Homo sapiens frequencies, seed 42, the
specified LCG, a cumulative-probability linear search for each random base,
three headers, and lines of 60 bases. The three record sizes are `2*n`, `3*n`,
and `total-5*n` for `n = floor(total/10)`. The last record takes the small
remainder so total bases are exactly 1 or 25 MiB. Agentlang creates its output
in `Bytes`; the comparison implementations use their ordinary byte buffers.

Reverse complement reads a FASTA fixture in growing 64 KiB chunks, preserves
headers, reverses each record independently, applies the full IUB complement
(including lowercase input and U), and wraps output at 60 columns. Agentlang
uses `Bytes` for both input and output. A file argument represents redirected
input for the common adapters; it lives on the container's `/tmp` tmpfs.

The oracle uses exact decimal probability thresholds and a line-oriented
reverse-complement implementation, separate from the measured scalar loops.
Its 10,000-base input (`N=1000`) matches the SHA-256 hashes of the published
[FASTA output](https://benchmarksgame-team.pages.debian.net/benchmarksgame/download/fasta-output.txt)
and [reverse-complement output](https://benchmarksgame-team.pages.debian.net/benchmarksgame/download/revcomp-output.txt).
The 1 MiB and 25 MiB digests are also pinned in the runner. Every process's
complete DNA output is hashed and checked outside the timed interval. The tests
also exercise uneven lengths, all complement codes, CRLF, multiple records,
and intentionally incorrect checksums and hashes.

## Measurement scope

Each JSON result reports wall-clock time, process peak RSS in KiB, and, for
trees, logical allocated nodes per second (the nodes in the stretch, retained,
and short-lived trees divided by wall time). This is **node allocation
throughput**, not a count of calls to the OS
allocator or a byte-allocation rate: an agentlang arena obtains backing storage
in larger blocks, whereas the native heap ports allocate individual nodes.
Wall time covers process startup, input reading, initialization, allocation,
tree traversal or DNA generation, output to tmpfs, and process teardown. It
does not include compiling, generating the independent fixture, hashing the
output, or checking the checksums in the runner. Peak RSS is `wait4`'s process
high-water mark, including runtime startup and output buffers. The C I/O adapter
is shared by the C, C++, Rust, and Zig kernels; it does not implement their
measured kernels.

The report records compiler/runtime versions, source hashes, build flags, the
agentlang bundle identity, machine conditions and per-process results. A single
round is a correctness and measurement smoke run, not a steady-state or
statistical comparison: Java and the other managed runtimes start cold, there is
no warmup, and CPU scheduling and concurrent load affect wall time. Use several
rounds and a suitably controlled machine for performance conclusions.
