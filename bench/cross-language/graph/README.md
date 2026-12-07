# Deterministic graph and pathfinding benchmarks

This suite compares agentlang (generated C compiled by GCC and Clang), C++,
Rust, Go, Zig, Java, Node.js and Python on Dijkstra, A*, breadth-first search,
depth-first search and Kahn topological sort. The production sizes are 10,000,
50,000 and 200,000 vertices. The agentlang implementation stores vertices in
`Arena<Vertex>`, links them with `Handle<Vertex>`, and uses `Seq` for the index,
binary heap, queue/stack, observed visitation order and reconstructed path.

From the repository root, choose an available CPU and run:

```sh
bench/docker/run.sh test
bench/docker/run.sh --cpu 5 --pmu -- \
  python3 -IB bench/cross-language/graph/graph_bench.py --cpu 5 --counters > graph-run.json
```

The default 18 rounds rotate all nine implementations forward and backward;
this is a lengthy run. For a correctness smoke test, add `--sizes 16 100
--rounds 1`; to select one or more algorithms, add e.g. `--modes dijkstra astar`.
Without `--counters`, no PMU permission is needed and the counter fields are
`null`. With `--counters`, missing or inaccessible hardware counters fail the
run, not silently produce zeros. On a hybrid CPU the generic events can be
unavailable on some cores; select a core on which they report running time.
All compilers and programs, including agentlang, are built and run in the
same pinned container.

## Graph contract and checks

Each directed graph starts from seed 12345. For every vertex in increasing
order, the unsigned 32-bit LCG `s = s * 1664525 + 1013904223` advances twice
per random edge. The ordinary graph has a ring edge `(v + 1) % n` of weight
`(v * 17 + 12345) % 9 + 1`, followed by three edges with destination
`first_random % n` and weight `second_random % 9 + 1`. Self-loops and repeated
edges are retained. The ring makes every vertex reachable from zero.

The topological graph uses the same random draws, but has up to three forward
edges `v + 1 + first_random % (n - v - 1)` per vertex; the last vertex has no
edges. Its initial zero-indegree vertices enter the queue in increasing order.
For A*, the grid dimensions are 100×100, 200×250 and 400×500, respectively.
A cell is blocked when it is off the top row and rightmost column and
`(v * 31 + 12345) % 7 == 0`. Neighbors appear north, east, south, west;
the top row and rightmost column guarantee a path to the lower-right goal.

BFS and iterative DFS mark a vertex when enqueued or pushed. DFS pops the last
entry; BFS and Kahn use FIFO queues. Dijkstra and A* use a binary heap with
`(distance, vertex)` and `(distance + Manhattan distance, vertex)` priority,
respectively; stale heap entries are ignored. A* records predecessors only
when a distance improves, then reconstructs a start-to-goal path. Dijkstra's
exact checksum is
`sum((vertex + 1) * shortest_distance[vertex])`. A* reports the goal distance;
the other traversals report their visit count. `oracle.py` independently
constructs the graph and computes the expected full order, path and checksum
outside the measured process. **Every sample compares every vertex in the order
and reconstructed path**, and its checksum, before the runner accepts it. The
report retains sequence lengths and SHA-256 digests of their little-endian u32
values only to keep the JSON compact; the digests do not replace the full
comparisons. Unit tests additionally
check Dijkstra against Bellman–Ford, A* against grid BFS, topological edges, path validity and
fixed small traversal examples, including deliberately wrong results.

## Interpreting measurements

Each sample launches a fresh process. The internal monotonic wall timer covers
graph generation, allocation, one algorithm, checksum and reclamation that
occurs before the call returns. It excludes process startup and JSON output.
The agentlang timer includes cell dispatch and the teardown of its temporary
graph; its result sequences remain live for validation. C++ and Rust release
their graphs on return; Zig's C launcher allocates and frees its workspace
inside the timer. Go, Java and Node.js may reclaim their graphs later. Python
normally releases its graph by reference counting. Their data layouts and
allocation strategies differ; these are whole-workload comparisons, not
identical-layout algorithm microbenchmarks.

The native measurement launcher reports each child's peak RSS (`wait4`) and,
when requested, Linux user-mode hardware branch instructions, branch misses,
cache references and cache misses. Counters include the whole process,
including startup, initialization, JSON output and all child threads, and are
not confined to the wall-timed region. Each event carries raw count, enabled
and running times and a scaled estimate for multiplexing. Median scaled counts
and maximum RSS across samples are included alongside the raw observations.
Hardware cache events are CPU-specific; they should not be read as a portable
cache-level miss rate. RSS includes runtime and harness memory.

Java and Node execute a single cold invocation per process, so these numbers
do not establish JIT steady state. A short run is useful for verification but
has limited statistical value. The JSON records tool versions, flags, source
hashes, bundle hashes, execution order, CPU and pre/post machine conditions;
review interference from other work on the chosen core when interpreting it.
