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
The recorded run used revision `5cbc3b5` with this benchmark script and accompanying documentation
changes uncommitted; the application and compiler sources were unchanged.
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
| HTTP handler patch-to-visible | Invocation of `agentlang patch` after writing the prepared patch | The first correct HTTP response from the existing listener |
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
`AGENTLANG` or `AGENTLANG_HOST` is supplied, the benchmark uses that executable instead of
rebuilding it. `make asan` also selects the separately built ASan/UBSan providers. The report
identifies these non-default build conditions; only the default build is comparable with the
reference protocol. The report records the revision, binary SHA-256
digests, compiler versions, OS, CPU model, original CPU affinity, worktree status and the
single CPU selected from it; the benchmark and all its children inherit that affinity. Compare
runs on the **same recorded machine and CPU**, with the same dependencies and build flags.

* **Game:** run `examples/grid-runner/game.al`, paused, on a 640×480 Xvfb display. After two
  warm-up movements, alternate Right and Left for 24 measured movements between `(2,6)` and
  `(3,6)`. Each measurement runs from key injection through the real game tick until the expected
  green pixel is visible. Check position, score, input, provider errors, and the previous black
  pixel for every movement. This is serialized input-to-visible latency, **not** a GPU frame
  interval or a desktop display measurement; it includes the X11 oracle and control RPCs.
* **Server:** run `examples/http-server.alproj` on loopback. One warm-up and 20 measured rounds
  each use two simultaneous clients, eight complete `GET /` connections per client. Verify every
  complete HTTP response and the server's accepted/completed/request counters. Report throughput
  per round and latency for all 320 measured requests. Then alternate the existing handler patch
  and its inverse: one warm-up and 20 measured edits. Time from invoking `agentlang patch`
  through the first correct response; verify the listener and process survive each edit.
* **CLI and tool:** after one warm-up, use 20 fresh processes for `agentlang --json explain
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
recorded reference, percentile ranks, process output, timeout and child cleanup without Xvfb.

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
selected CPU, record the load and inspect the distribution rather than treating the p95 as a
worst-case bound. With 24 samples, two observations over 50 ms are enough to miss the p95 target.
The benchmark does not establish a bound under concurrent load or for a physical display.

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

Run `sh tests/e2e/linux-language/tune.sh` on the current reference machine to compare complete
distributions for the current workload. The script requires the recorded machine, toolchain,
dataset and budgets to match, runs `perf.sh` with its reference release builds even when the
enclosing test suite supplies another toolchain, and fails for a
missed budget. It does not compare the historical byte-fill runs.
