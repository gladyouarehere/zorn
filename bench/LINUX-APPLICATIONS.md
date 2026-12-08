# Linux application performance

These are **release targets, not claims that a measurement has passed**. They are fixed before
performance tuning. `sh tests/e2e/linux-language/perf.sh` builds and measures the shipped
applications, fails on an incorrect output or an unavailable required service, and prints one JSON
report. As with the other benchmarks, a missed budget is reported in `within_budget`, not hidden or
turned into an unrelated correctness failure. Release qualification must address every miss.
An unavailable Xvfb or development package is reported as a skip (exit 77), not a measurement.

The [reference run](linux-application-reference.json) records the current workload and measurement
protocol. Its `machine.revision` is the checkout's HEAD; `worktree_dirty` records whether the
checkout was modified, and `benchmark_sha256` identifies the benchmark implementation measured.
The recorded run used revision `b177e56` with the benchmark script its `benchmark_sha256` names and
accompanying documentation changes uncommitted; the application and compiler sources were
unchanged. It predates the [game pipeline stages](#game-pipeline-stages), so it has no
`game_pipeline` section.
The [original reference](linux-application-original-reference.json) and
[tuned run](linux-application-tuned.json) are historical measurements of the former, smaller
word-count input and sample counts; they are not comparable with the current workload.

| Metric | Target | Rationale |
|---|---:|---|
| Game input-to-visible p95 | ≤ 50 ms | Three 60 Hz frame periods is an initial interactive response target. |
| HTTP server median throughput | ≥ 100 requests/s | A small local service should sustain at least 100 complete requests each second. |
| HTTP request p95 | ≤ 100 ms | A local request should complete within a tenth of a second. |
| CLI startup p95 | ≤ 100 ms | A fresh simple command should respond within a tenth of a second. |
| Word-count elapsed p95 | ≤ 3000 ms | A small text-processing command should finish within three seconds including launch. |
| Word-count peak RSS | ≤ 131072 KiB | A small input should not require more than 128 MiB for the largest process. |
| Handler edit to visible response p95 | ≤ 3000 ms | A local edit should become observable within three seconds, including compilation. |

## Timing boundaries

| Track | Start | End |
|---|---|---|
| Grid Runner input-to-visible | Injection of a known key | The expected movement pixel after game input and tick processing |
| HTTP handler patch-to-visible | Invocation of `zorn patch` after writing the prepared patch | The first correct HTTP response from the existing listener |
| [Blind live authoring](live-edit/PROTOCOL.md) | Arrival of a previously unseen edit request, before scope discovery | The first independently observed correct pixel, audio sample or gameplay event in the same game session |

The first two tracks exercise application controls. Blind live authoring includes
discovery, edit preparation, verification/build, commit and the wait for the
observed effect. The protocol also reports matched native game throughput in its
own rows with fixed replay inputs and independently verified outputs.

## Fixed protocol

Run on Linux 5.3 or later with Python 3.9 or later, Rust/Cargo, a C compiler, Xvfb, SDL2,
X11/XTest and PulseAudio development files. The test uses a private Xvfb display and the sound provider's silent capture
sink; it does not use or control the user's display. The display is a random free number from
1000 upwards that Xvfb locks before it creates a socket (the rule of `tests/e2e/lib/xvfb.sh`);
`Xvfb -displayfd` is not used because it skips that lock and can take the desktop's display. It builds the CLI with `cargo build --release
--locked`, the runtime and providers with C17 `-O2`, and generated cells with their normal C17
`-O2` contract. The compiler cache is `build/linux-application-perf`; the runtime and providers
are rebuilt in a private temporary directory. When
`ZORN` or `ZORN_HOST` is supplied, the benchmark uses that executable instead of
rebuilding it. `make asan` also selects the separately built ASan/UBSan providers. The report
identifies these non-default build conditions; only the default build is comparable with the
reference protocol. The report records the revision, binary SHA-256
digests, compiler versions, OS, CPU model, original CPU affinity, worktree status and the
single CPU selected from it; the benchmark and all its children inherit that affinity. Compare
runs on the **same recorded machine and CPU**, with the same dependencies and build flags.

* **Game:** run `examples/grid-runner/game.zorn`, paused, on a 640×480 Xvfb display. After two
  warm-up movements, alternate Right and Left for 24 measured movements between `(2,6)` and
  `(3,6)`. Each measurement runs from key injection through the real game tick until the expected
  green pixel is visible. Check position, score, input, provider errors, and the previous black
  pixel for every movement. This is serialized input-to-visible latency, **not** a GPU frame
  interval or a desktop display measurement; it includes the X11 oracle and control RPCs. Every
  measured movement is also split into causal stages from monotonic timestamps (see
  [game pipeline stages](#game-pipeline-stages)); the instrumentation does not change the
  measured interval.
* **Server:** run `examples/http-server.zornproj` on loopback. One warm-up and 20 measured rounds
  each use two simultaneous clients, eight complete `GET /` connections per client. Verify every
  complete HTTP response and the server's accepted/completed/request counters. Report throughput
  per round and latency for all 320 measured requests. Then alternate the existing handler patch
  and its inverse: one warm-up and 20 measured edits. Time from invoking `zorn patch`
  through the first correct response; verify the listener and process survive each edit.
* **CLI and tool:** after one warm-up, use 20 fresh processes for `zorn --json explain
  E_USAGE` and 20 for the prebuilt `examples/word-count` bundle. Generate 4,096 distinct UTF-8
  words from eight multilingual prefixes and their zero-padded indices; repeat the even-indexed
  words in reverse order. The resulting 74,752-byte input contains 6,144 tokens and exercises
  repeated text-map growth. Verify the explain envelope is identical each time and every output
  byte matches independently counted and sorted words. Report input/output hashes and counts.
  The CLI measurement includes command dispatch, not just process creation. Word-count elapsed time
  includes the CLI and host; `wait4` peak RSS is the largest individual process in that waited
  process tree, not the sum of concurrent processes. A Linux pidfd waits for process exit without
  periodic polling; `wait4` reaps the child and records its peak RSS. The same wait has a 60-second
  timeout, after which the child is killed and reaped.

Distributions use the sorted upper middle sample as median and nearest-rank p95. Each contains at
least 20 observations, so the p95 rank precedes the maximum (the measured values may still tie).
Timings are monotonic wall time; network throughput includes the client threads. The source revision identifies
the checkout's `HEAD`; record any uncommitted changes separately. Results describe this specific
software and machine, not other desktops, GPUs or production traffic. The benchmark makes no
before/after speedup claim: retain the JSON from both runs and compare their output hashes and
recorded conditions before tuning or claiming an improvement.

Run `python3 -B -m unittest discover -s bench -p test_linux_application.py` to check the fixture,
recorded reference, percentile ranks, process output, timeout, child cleanup, game pipeline
attribution and trace parsing without Xvfb.

## Game timing and load

The 50 ms target was met on the reference workstation in the qualifying run. Five standalone
runs after an earlier miss, at a reported load average of about 2, had p95 of 16.2–16.4 ms
and maximum at most 16.8 ms. The miss occurred during concurrent builds, at a reported load
average of about 6: two of 24 samples took roughly 64–66 ms and missed the p95 target.
These are observed conditions, not a guarantee based on the machine-wide load average.

The game measurement includes the pixel oracle (`tests/e2e/linux-language/game-x11.c`). In the
qualifying run, the oracle slept 50 ms after a mismatched frame before checking again, which could
add up to 50 ms of retry wait when the first probe preceded the new frame. The oracle now polls at
1 ms intervals (same 5 s timeout) to remove that 50 ms quantization step; the 16 ms provider poll
(`providers/window/window.c`) and CPU contention can still affect the measured latency.

For comparison with the qualifying run, measure without competing CPU-intensive work on the
selected CPU, check the recorded load (`game_pipeline.scenarios.idle.conditions`, below) and
inspect the distribution rather than treating the p95 as a worst-case bound. With 24 samples, two
observations over 50 ms are enough to miss the p95 target. The benchmark does not establish a
bound under concurrent load (the `cpu_load` scenario below has no budget) or for a physical
display.

## Game pipeline stages

The report's `game_pipeline` attributes each movement's latency to the process that spent it.
Every timestamp is `CLOCK_MONOTONIC` in nanoseconds (`time.monotonic_ns()` in the benchmark,
`clock_gettime` in the C helper, the providers and the host), so readings taken by different
processes on one machine compare directly.

| Milestone | Recorded by |
|---|---|
| Measurement start and end | The benchmark, before it starts the key oracle and after the pixel oracle exits: the interval above. |
| X11 key injection | `game-x11 … key WINDOW KEYSYM --timestamps`: `inject_ns` just before the XTest press request, `synced_ns` after `XSync` returned. |
| SDL event arrival | `zorn-window --trace FILE`: `arrival_ns` when SDL's event filter saw the press, `sent_ns` after it was sent to the host, and the provider's last poll wakeup (`wake_ns`; `wake_fds` 0 means the 16 ms poll timed out). |
| Host step start and end | `inspect` after the movement: `timing.last_step_start_ns` and `last_step_end_ns` of the step that consumed the input. No step runs between that step and the query. |
| Frame submit and present | The window trace: `recv_ns` when the provider received the frame, `submit_ns` just before `SDL_UpdateWindowSurface`, `present_ns` after it returned. |
| Pixel observation | `game-x11 … pixel WINDOW X Y COLOR --timestamps`: `observed_ns` at the end of the probe that read the expected pixel, `last_miss_ns` at the end of the last probe that did not, and the probe count. |

The stages of one movement form a causal chain and sum to its input-to-visible time:

| Stage | From → to | Covers |
|---|---|---|
| `oracle_launch` | start → injection | Starting the key oracle, connecting to Xvfb and finding the window. |
| `x11_to_provider` | injection → event arrival | The X server delivering the key, the provider waking and SDL translating the event. |
| `host_pickup` | arrival → consuming step running | Waiting for the benchmark's next `tick`; zero when the event arrived during the step. |
| `host_to_provider` | step running → frame received | The game step up to its frame submission and the provider waking for the packet. |
| `provider_render` | frame received → submit | Tiled conversion and scaling into the window surface. |
| `display_to_oracle` | submit → observation | `SDL_UpdateWindowSurface` publishing the surface to Xvfb and the oracle's polling. |
| `oracle_exit` | observation → end | The pixel oracle exiting and the benchmark collecting it. |

`concurrent_ms` reports intervals that overlap the chain instead of extending it: the XTest round
trip (`x11_sync`), the provider's event forwarding (`provider_forward`), the whole host step
(`host_step`, which can end after the provider received its frame) and the `SDL_UpdateWindowSurface`
call (`present_call`, which can return after the oracle saw the pixel). `ticks_per_input` counts
the steps the benchmark ran until the game consumed the input. Each scenario reports per-stage
distributions, every sample's split, and the slowest sample with its dominant stage. A missing
trace record or milestones out of causal order fail the benchmark rather than misattribute a stage.

**Scenarios.** `idle` runs without competing work and alone supplies
`game_input_to_present_ms` and its budget, as before. `cpu_load` repeats the game and sound
measurements after the server and CLI workloads, with `LOAD_WORKERS` (one) always-runnable
process pinned to the measured CPU at the benchmark's priority. One such process keeps the
measured CPU fully busy, as a parallel build with one job per CPU would; raise `LOAD_WORKERS` to
study heavier contention. Each scenario's `conditions` record the workers' CPU time and share of
the scenario's wall time, the measured CPU's busy share from `/proc/stat` (including unrelated
processes) and the load averages before and after. The load scenario has no budget: it shows the
effect of a fixed, recorded contention, not a bound.

**Sound underruns.** After the game, each scenario plays five streams of the documented tone
(`providers/sound/tone.zorn --tick-ms 16 --max-ticks 30`): ten 4096-byte packets of 21.33 ms, one
per 16 ms host tick. `zorn-sound --trace FILE` counts underruns against an ideal 48 kHz sink
that starts playing with a stream's first packet: a packet that arrives after all earlier audio of
its stream would have played is one underrun, and the sink restarts from that packet. The second
packet has the least slack, 5.33 ms. The report gives total and per-stream underruns, the summed
gap and the largest gap, and every stream's captured PCM is checked byte for byte. The model
measures the producer's delivery against real time; it is not an audio server's underflow count,
which also depends on device buffering.

The traces cost the window provider one `write` per forwarded event, after sending it, and one per
client frame, after `SDL_UpdateWindowSurface` returned. The host `inspect` between movements lies outside
the measured interval.

## Native frame pacing through a code edit

This is a throughput workload, separate from the single-frame functional checks in
`tests/e2e/linux-language/render.sh`. It uses Linux, Xvfb (with `-fakescreenfps`),
X11/XTest development headers and the SDL2 software window provider. From the root:

```sh
make -C runtime && make -C providers/window
(cd compiler && cargo build --locked -p zorn-cli --bin zorn)
python3 bench/live-edit/frame-pacing-tests.py
python3 bench/live-edit/frame-pacing.py --profile smoke > smoke.json
# Schedule separately on the machine to qualify:
python3 bench/live-edit/frame-pacing.py --profile native-4k-8k > native.json
```

Smoke uses 320×200 for 64 refresh slots. The scheduled profile gives each of
320×200, 1920×1080, 3840×2160 and 7680×4320 the same 120 slots. Each resolution
runs four fresh sessions: idle or a real code-only `patch`, each with the inspector
off or one `inspect --brief` RPC per tick. The driver requests one step per
absolute 60 Hz slot, skipping elapsed slots instead of issuing catch-up bursts.
Xvfb's nominal refresh is fixed at 60 Hz; there is no physical scanout or GPU claim.
Compare on the same recorded CPU/affinity, SDL version and ambient load.

The cell prepares a native RGBA pattern once. Each step changes one pixel to
encode the next accepted frame number, the code version and the number of Right
presses consumed, then offers the **entire** buffer. One verified warm-up frame
is excluded. Four XTest press/release pairs run independently of host progress;
the patch CLI starts a quarter of the way through the run. The same pinned
window must show the requested phase and final input count. The X11 observer
reads adjacent pixels at all four corners and the center, with the marker
unchanged across readback. A scaled texture cannot satisfy these checks.

JSON distinguishes accepted host sequence numbers (sampled after a tick;
`tick_reply_ns` is an upper bound on acceptance), provider frames (receipt,
surface submit and present-return timestamps), and distinct correct X11 images.
All timestamps use `CLOCK_MONOTONIC`. Intervals use nearest rank; a missed
deadline is a refresh slot with no new frame **at that stage**, including empty
start/end slots. Later bursts cannot repay a miss. The largest patch-time gap
is the longest consecutive-frame interval intersecting CLI invocation through
completion, or `null` without observations bracketing the edit.

The ring budget is one native payload rounded to 64 KiB, not the production
default queue depth. One successful enqueue therefore establishes the exact peak
queued **payload** bytes; `backpressure` counts `-EAGAIN` offers. Source-accounted
traffic per displayed frame is two full payload copies (host to arena, arena
to retained image) plus one full drawable conversion. Internal SDL/X11 copies
are unknown, not zero. Patch snapshots and initialization are not per-frame copies.
`missed_target` reports a measured miss, not success at 60 Hz. Incomplete
evidence or unavailable prerequisites produce `missing_proof` and a nonzero
exit; timing misses alone do not fail the collection command.

**Measured example, not a release qualification.** At `8596099` with this
benchmark added, an Intel Core Ultra 7 255H (Linux 7.3.6, SDL 2.32.74,
one-minute load 5.80–7.04 at trial start) produced the following **independently
observed** counts over 120 slots. All 16 trials verified the native pixel
pattern and all four inputs. Counts include an already-queued last frame that
can arrive after the measurement window; the deadline metric does not.

| Native size | Idle / inspector off | Idle / on | Edit / off | Edit / on | Largest edit gap, off / on |
|---|---:|---:|---:|---:|---:|
| 320×200 | 120 | 120 | 120 | 120 | 17.32 / 17.54 ms |
| 1920×1080 | 120 | 120 | 118 | 120 | 28.45 / 18.38 ms |
| 3840×2160 | 91 | 92 | 109 | 99 | 31.62 / 31.98 ms |
| 7680×4320 | 27 | 29 | 26 | 21 | 85.15 / 145.90 ms |

Neither 4K nor 8K sustained 60 Hz in any condition. At 8K with an edit and
inspection, 72 offers hit backpressure and 99 refresh slots lacked a distinct
correct image. The queue held at most one 132,710,400-byte payload.

## Byte-buffer initialization

The HTTP parser initializes an 8,192-byte request buffer by repeatedly appending a literal byte.
On the reference CPU, five paired measurements of 500 initializations took 10.107, 9.708, 9.810,
9.854 and 9.595 ms before tuning, and 8.110, 7.862, 7.781, 15.483 and 7.856 ms after. The
median fell from 9.810 to 7.862 ms (19.9%). This isolates initialization, not whole requests.

The historical [before](linux-application-original-reference.json) and [after](linux-application-tuned.json)
application runs use the same dataset and host binary. The after run used revision `e4ed232`
with this byte-fill change uncommitted; its CLI digest identifies the measured build. The after
run used Xvfb 21.1.26. Median server throughput was 14,993 versus 16,936 requests/s over three
rounds per run. All budgets passed; these samples are not a general performance guarantee.

`sh tests/e2e/linux-language/tune.sh` runs on any Linux machine (it is part of `make test`): it
checks the application output through `perf.sh`, requires the dataset and budgets to match the
current reference, and fails for a missed budget. It runs `perf.sh` with its reference release
builds even when the enclosing test suite supplies another toolchain. It prints the complete
before/after distributions for the current workload and lists the machine conditions (kernel,
CPU, affinity, toolchain, build) that differ from the reference; away from the reference machine
that comparison is informational only. For a strict before/after regression comparison, run
`sh tests/e2e/linux-language/tune.sh --reference-machine` on the current reference machine: it
also fails when any recorded machine condition differs. It does not compare the historical
byte-fill runs.
