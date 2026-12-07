# `al-bench-latency`: patch latency, pause, eval and checkpoint

For mixed owned states and comparisons with process restart, JVM HotSwap and BEAM code loading,
see [OWNED.md](OWNED.md).

Ticket tk-fe5ae0, items 4, 5 and the `eval`/checkpoint half of item 6. A standalone Cargo package
(its own `[workspace]`, not a member of `compiler/`) that links the compiler crates in process and
drives real `agentlang-host` processes over their socket.

## Build and run

```bash
# Always build into the ignored compiler target directory (never bench/latency/target/).
CARGO_TARGET_DIR="$REPO/compiler/target" cargo build --offline --release \
    --manifest-path "$REPO/bench/latency/Cargo.toml"
make -C "$REPO/runtime" all                      # agentlang-host
"$REPO/compiler/target/release/al-bench-latency" [--quick] [--runs N] \
    [--agentlang PATH] [--host PATH] [--store-dir DIR]
```

- `--runs N` (default 30): samples per patch-latency row, `eval` and checkpoint row (100 MiB
  checkpoint rows are capped at 10 runs: each writes, syncs and restores about 118 MB).
- `--quick`: 5 runs, 1 KiB and 1 MiB only, 1 CLI patch per row, 2 pause repeats (about 9 s).
- `--agentlang`: the CLI (default `$AGENTLANG`, else `compiler/target/release/agentlang`, else
  `debug/`). The CLI is used for `run --detach`, `stop`, the reference `agentlang patch` and the CLI
  `eval`. Its build profile matters for those numbers (a debug CLI adds about 15 ms to `eval`).
- `--host`: `agentlang-host` (default `$AGENTLANG_HOST`, else `runtime/build/agentlang-host`).
- `--store-dir`: where the checkpoint benchmark creates its stores (default `/var/tmp`, usually
  disk-backed; `/tmp` is often tmpfs, where `fsync` costs nothing).

Stdout gets exactly one JSON object and stderr gets progress. Exit code 0 means success, 1 any
error (including a wrong result), 2 a usage error. Timings never fail the run. Every host runs in a private
`AGENTLANG_RUNTIME_DIR` (`/tmp/albl…`, mode 0700). Every host is stopped by `shutdown` and killed
if it does not exit, also on errors, panics and SIGINT/SIGTERM. All scratch, runtime and store
directories are removed at the end.

## Workload

`bench/programs/state.al.tmpl` with `N` = 32 / 32768 / 3276800 elements of 32 bytes: nominal
state sizes of 1 KiB / 1 MiB / 100 MiB. Actual checkpoint sizes are 1382 B, 1.18 MB and 118 MB, and the
100 MiB host uses about 151 MB live. The host is started from a bundle built in process once per
size (`build_bundle`), so host starts never include the C compiler. The client checks that the
locally computed `ir_hash` equals the live one (`inspect`) before each run.

Patches alternate between two variants, so one host takes any number of them (ping-pong). Every
patch text is generated against the program the host currently runs (`base #<live ir_hash>`), and
the client tracks the merged program and the generation.

- **code-only**: replaces `bstate.step`, changing `s.tick + 1` ⇄ `1 + s.tick`. The semantics stay
  the same and the state type is unchanged.
- **migrating**: adds field `e: u64` to the arena element `P` with
  `migrate P#<hash> -> P (old) { return P { e: 0u64, ..old }; }`, and removes it again with an
  explicit field-by-field `migrate`. `init` is replaced to match. The root `S` is derived
  structurally (`Arena<P>` with the same slots), so **every element is converted**, and the
  derived migration copies the whole arena.

## Item 4: patch latency (`patch_latency`)

The host is started `--paused`. Each run rebuilds the patch from source and submits it with
`probation_ticks: 1`, `snapshot: "full"`, `deadline_ms: 60000` (the default 200 ms would refuse
a 100 MiB migration). Phases, in milliseconds:

| Phase | Includes |
|---|---|
| `verify` | parse the patch text + `al_check::verify_patch` against the live IR (merge and full verification, including the migration plan). Fetching the live IR over the socket is **not** included. |
| `generate` | `PatchBuild::new` (decode the merged IR, finalize the base) + `generate_patch` (C17 text + manifest). The target triple is detected once beforehand. |
| `compile` | `build_patch_bundle` wall time minus `generate`: compiler profile detection (`cc` version and target queries), `cc -O2` of the translation unit, stack qualification (`-fstack-usage`), the `nm` symbol check, and writing the bundle files by temp file + `rename`. |
| `submit_to_commit` | client-side round trip of the `patch` RPC with the prebuilt `.so`: queueing to the next update point, copying into the private generation directory, `dlopen`, gates, candidate state (clone for code-only `snapshot: full`, `migrate` for migrating), invariant gate, one probation step + invariants, commit. No store is configured, so there is no journal `fsync`. |
| `total` | sum of the four. |

Checked on every run: the reply's `old_gen`/`new_gen` (consecutive), `migrated` and
`probation_ticks`. The tick advances by exactly 1 (the probation tick, on a paused host). The
arena still has `N` elements with their original values (`a..d` equal to the slot index, `e == 0`
when present; sampled at both ends). After each row, `inspect` must report the expected
`ir_hash` and generation.

`cli_patch_ms_median` is the wall time of `agentlang --json patch <socket> <file>` (process start,
`inspect` + `source` fetch, verify, build, submit). It uses min(runs, 5) runs (1 in `--quick`) and
the same checks, and is for reference only.

The budget (`≤ 5 ms`, code-only only, states up to 1 MiB) is compared with the **median**
`submit_to_commit`. Larger rows set `budget_submit_to_commit_ms` and `within_budget` to `null`:
a full snapshot copies the whole state, and at 100 MiB the copy alone takes longer than the
budget on the reference CPU ([RESULTS.md](../RESULTS.md#100-mib-full-snapshots-scope-of-the-submit-budget)).

Code-only rows also carry `memory`, read after the timed runs (migrating rows have `null`):

| Key | Content |
|---|---|
| `element_bytes` | occupied elements × element size: the state's payload |
| `copied_bytes` | what the clone copies: the root block plus the slots and generations below the arena's high-water mark, computed from the manifest layout and the arena's `slots` |
| `live_charged_bytes`, `snapshot_charged_bytes` | bytes charged to the live domain and to the newest snapshot domain (`inspect`), including spare arena capacity that the clone reserves without touching |

The run fails if the snapshot is not charged exactly like the live state, or if the charged
bytes minus the copied bytes are not a whole number of spare slots.

## Item 5: pause (`pause`)

The host ticks freely with `--tick-ms 16`. One sample:

1. An `exec` unit sets `state.last_ns = 0; state.max_gap_ns = 0;`. The next tick then records no
   gap, so the time of the `exec` itself is excluded.
2. Wait until at least 6 more ticks have run.
3. Submit the prebuilt patch (patches and reset units are cached per base program, so the
   compiler is not in the loop) with the case's `snapshot`/`probation_ticks`.
4. Wait until at least 5 more ticks have run, then read `max_gap_ns` through the `state` RPC.

The state's `step` records the largest gap between two consecutive steps through
`al_clock_now_ns`. Probation steps count as steps, because they are what the application sees.
Checks: the patch result as above, the tick count continues across the patch, `max_gap_ns > 0`,
and the element values are preserved.

`max_gap_ms` is the worst sample, `median_max_gap_ms` the median of the per-sample maxima, and
`pause_ms = max_gap_ms − tick_ms` (the time the patch stole from the frame schedule). The budget
(one tick period, 16 ms) is checked against `pause_ms` for states up to 1 MiB, and is `null` above.

Cases: `code_only_full_p0`, `code_only_none_p0`, `code_only_full_p1` (the default path),
`migrating_p0`, `migrating_p1`, each on every size (100 MiB only in the full run). 5 repeats each,
2 in `--quick`.

Caveats:
- The host schedules ticks at a fixed rate (`next += period`) and serves requests in the idle
  time between ticks. A patch that fits in the remaining slack of its period delays no tick, so
  `pause_ms` is the time stolen **at the phase the request happened to arrive**, between 0 and the
  host-side patch time. The worst case (a request arriving just before a tick) is bounded by
  `submit_to_commit` from item 4 plus one step.
- With one probation tick, the probation step runs inside the patch, after the clone or
  migration. It splits the stall into two gaps, so `*_p1` can show a *smaller* max gap than `*_p0`
  on large states. Across runs, 100 MiB code-only full measured 44–64 ms at p1 and 68–70 ms at
  p0.
- With 5 repeats the numbers are noisy, and other load on the machine shows up directly.

## Item 6 (part): eval and checkpoint

- **`eval`** (1 KiB host, paused): `host_roundtrip_ms` is the `eval` RPC round trip with a prebuilt
  unit for `state.tick` (`check_eval` + `build_unit`): load, gates, guarded run, JSON
  serialization, unload. `cli_roundtrip_ms` is the wall time of
  `agentlang --json eval <socket> 'state.tick'`, which includes CLI start-up, fetching the live IR,
  checking, **compiling the unit with `cc`**, and the RPC. Both check the value against the
  current tick. The cost of `eval` does not depend on the state size (it reads one field).
- **checkpoint**: a host is started `--paused --store=<dir>` on a fresh store under
  `--store-dir`. The store's creation writes the tick-0 anchor, which is not timed. The host runs
  7 ticks, then `write_ms` is the round trip of the `checkpoint` RPC: encoding with the reflective
  walker, writing, `fsync`, rename, directory sync and the journal record. The reply's `tick` must
  be 7 and its `bytes` constant. `restore_ms` is the wall time of
  `agentlang run <bundle> --detach --paused --store=<dir> --restore` until the host is ready: CLI
  start, host start, store open and lineage checks, loading the stored artifact, decoding and
  validating the checkpoint, and the invariant check. The restored tick must equal 7 and the
  element values must be intact. Each restored host is stopped again, and the clean shutdown
  writes one more checkpoint, which is not timed. `fresh_start_ms` is the same `run --detach`
  without a store (`init` builds the arena) for comparison. Without `--restore`, a fresh start
  on a store would also write a tick-0 checkpoint.
- Checkpoint timings depend on the file system. Report which one `--store-dir` was on (`df -T`).

## Doubts and open points

- DESIGN.md does not define "pause" when probation ticks run inside the patch. Here a probation
  step counts as a tick.
- The host's fixed-rate scheduler makes the observed pause depend on the arrival phase (see
  above). A phase-aligned measurement would need a host hook and is not attempted.
- `submit_to_commit` is measured without a store. With `--store`, a commit adds artifact staging,
  a journal `fsync` and possibly a result checkpoint (DESIGN.md §7.8), and this benchmark does
  not measure it.
