# Mixed owned-state live-update benchmark

This benchmark measures the work an author incurs when changing a running cell whose state
contains owned data. Run all implementations in the same pinned benchmark container:

```sh
bench/docker/run.sh --cpu 2 -- python3 -IB bench/latency/owned_bench.py --runs 5 > /tmp/owned-latency.json
# Small functional run:
bench/docker/run.sh --cpu 2 -- python3 -IB bench/latency/owned_bench.py --quick --runs 1
```

Choose a CPU from `taskset -pc $$`. The wrapper builds the CLI in the container; the driver also
builds the production host, the latency tools, and all comparison programs there. It requires
Rust, Go, OpenJDK instrumentation, and Erlang/BEAM. It fails on a missing tool, wrong result,
invalid response or failed build rather than dropping a comparison. Progress goes to stderr;
stdout contains one JSON object. No generated binaries are placed in the repository.

The full run uses 1 KiB, 1 MiB, 16 MiB and 100 MiB of **logical bulk payload**. Half is
`Bytes`, one quarter is a `Seq<u64>` and one quarter is an `Arena<P>` of four-word `Copy` nodes.
The byte buffer and sequence live inside a struct with a UTF-8 `String` and `Seq<String>`; the
root also contains an owned payload enum and a populated, real `stdlib/textmap` map. Container
headers, the map, spare capacities and allocator overhead are additional. The enum, strings, map,
sequence endpoints, byte endpoints, arena length and end nodes are checked across patches. The
host validates the candidate, runs its invariants and compares all preserved logical values after
the isolated migration. It also checks that corrupting an interior byte or sequence element is
detected. The existing
`bench_host clone` digest now validates **every** clone, outside the timed interval.

The migration alternately adds and removes a field in `P`: the compiler derives conversion of
the arena and the containing state, including deep copies of the unchanged owned values. A
`P` with the added field is 40 bytes, so that generation's logical payload exceeds the nominal
size by one quarter of the arena's original payload. A
separate code-only patch alternates equivalent `step` bodies. A deliberately trapping probation
step must return `E_PROBATION_TRAP` with `rolled_back: true`, retain the previous generation and
restore the old state and tick. The ticking host uses a 16 ms period. Its per-sample maximum gap
is read after five ticks on either side of the patch; arrival phase and scheduling affect the
result. The tick-gap sample includes the ordinary tick period, not just extra pause time.

All time statistics are milliseconds, with nearest-rank p50, p95 and maximum. At least several
samples are necessary for meaningful percentiles. The `agentlang.owned_state` rows contain:

- `isolated_host.clone_ms`: `al_host_snapshot_take`, including domain allocation and reflective
  cloning. `migrate_ms`: `al_host_migrate`, including candidate allocation and the guarded,
  generated migration. Image loading, gates, validation and destruction are outside these times.
- `isolated_host.commit_ms`: in an actual migrating patch, from the host's final `on_commit`
  observer to publication of its active history entry. This covers the no-store commit decision,
  publication of state and grants, and history insertion. The observer calls add a small fixed
  overhead. Snapshot-budget cleanup and the request/reply are outside this interval. Between
  samples, a snapshot rollback restores the old program and state outside the timer.
- `live_patch.patches`: cold verification (without the CLI's optional reuse), C generation and C
  compilation/build separately, plus the
  full request-to-commit round trip. Compilation is the builder's elapsed time less the separately
  measured generation time, and also includes compiler profile detection, stack qualification,
  symbol checks and bundle writes. The code-only `no_snapshot_commit_roundtrip_ms` has neither a
  snapshot nor probation, but **does** include loading, gates, invariants and RPC overhead; it is
  not the isolated publication interval above. Migrating `submit_to_commit_ms` includes migration.
- `live_patch.probation_rollback_ms`: request through failed probation and reply, including the
  full snapshot; it is not the time for state restoration alone.
- `pause`: distribution of each sample's maximum tick gap for code-only full-snapshot and
  migrating patches, with zero probation ticks.

The Rust, Go and Java restart workers create the same logical bulk data, strings, active payload
and map, serialize them to a common binary format, exit, start a new process and restore them.
`serialize_ms` ends when the old process reports a closed file; `restart_reload_ms` then includes
old-process exit, new-process startup, full deserialization and content validation. `end_to_end_ms`
spans both. Files live on container tmpfs and are **not fsynced**: these numbers do not claim a
durable restart. Before timing, every implementation restores every other implementation's file,
and all three must reject a deliberately corrupted file. Validation checks every byte, sequence
item and arena field, plus the strings, payload and map. The workers' serializers are small
handwritten implementations, not claims about the fastest libraries for these languages.

JVM HotSwap uses `Instrumentation.redefineClasses` to alternate two implementations of one
method; BEAM uses `code:load_binary` to alternate two module versions. Neither changes the
stored state's schema. Each reports the operation time measured inside the process as well as a
client-observed time that includes verification of retained state. BEAM stores its bulk sequences
in immutable binaries; Java uses arrays. Thus these are useful code-change comparisons, not
equivalent migrations or a ranking of language runtimes. Java and BEAM may collect garbage.
