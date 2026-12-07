# Linux application performance

These are **release targets, not claims that a measurement has passed**. They are fixed before
performance tuning. `sh tests/e2e/linux-language/perf.sh` builds and measures the shipped
applications, fails on an incorrect output or an unavailable required service, and prints one JSON
report. As with the other benchmarks, a missed budget is reported in `within_budget`, not hidden or
turned into an unrelated correctness failure. Release qualification must address every miss.
An unavailable Xvfb or development package is reported as a skip (exit 77), not a measurement.

The [reference run](linux-application-reference.json) measured the application revision shown in
its `machine.revision` with the benchmark implementation in this commit. All targets passed in
that run; the maximum game observation was 65.97 ms despite a 16.30 ms p95.

| Metric | Target | Rationale |
|---|---:|---|
| Game input-to-visible p95 | ≤ 50 ms | Three 60 Hz frame periods is an initial interactive response target. |
| HTTP server median throughput | ≥ 100 requests/s | A small local service should sustain at least 100 complete requests each second. |
| HTTP request p95 | ≤ 100 ms | A local request should complete within a tenth of a second. |
| CLI startup p95 | ≤ 100 ms | A fresh simple command should respond within a tenth of a second. |
| Word-count elapsed p95 | ≤ 3000 ms | A small text-processing command should finish within three seconds including launch. |
| Word-count peak RSS | ≤ 131072 KiB | A small input should not require more than 128 MiB for the largest process. |
| Handler edit to visible response p95 | ≤ 3000 ms | A local edit should become observable within three seconds, including compilation. |

## Fixed protocol

Run on Linux with Python 3, Rust/Cargo, a C compiler, Xvfb, SDL2, X11/XTest and PulseAudio
development files. The test uses a private Xvfb display and the sound provider's silent capture
sink; it does not use or control the user's display. The display is a random free number from
1000 upwards that Xvfb locks before it creates a socket (the rule of `tests/e2e/lib/xvfb.sh`);
`Xvfb -displayfd` is not used because it skips that lock and can take the desktop's display. It builds the CLI with `cargo build --release
--locked`, the runtime and providers with C17 `-O2`, and generated cells with their normal C17
`-O2` contract. The compiler cache is `build/linux-application-perf`; the runtime and providers
are rebuilt in a private temporary directory. The report records the revision, binary SHA-256
digests, compiler versions, OS, CPU model, original CPU affinity and the
single CPU selected from it; the benchmark and all its children inherit that affinity. Compare
runs on the **same recorded machine and CPU**, with the same dependencies and build flags.

* **Game:** run `examples/grid-runner/game.al`, paused, on a 640×480 Xvfb display. After two
  warm-up movements, alternate Right and Left for 24 measured movements between `(2,6)` and
  `(3,6)`. Each measurement runs from key injection through the real game tick until the expected
  green pixel is visible. Check position, score, input, provider errors, and the previous black
  pixel for every movement. This is serialized input-to-visible latency, **not** a GPU frame
  interval or a desktop display measurement; it includes the X11 oracle and control RPCs.
* **Server:** run `examples/http-server.alproj` on loopback. One warm-up and three measured rounds
  each use two simultaneous clients, eight complete `GET /` connections per client. Verify every
  complete HTTP response and the server's accepted/completed/request counters. Report throughput
  per round and latency for all 48 measured requests. Then alternate the existing handler patch
  and its inverse: one warm-up and three measured edits. Time from invoking `agentlang patch`
  through the first correct response; verify the listener and process survive each edit.
* **CLI and tool:** after one warm-up, use five fresh processes for `agentlang --json explain
  E_USAGE` and five for the prebuilt `examples/word-count` bundle. The fixed UTF-8 input is 256
  repetitions of `alpha café β delta café\n`. Verify the explain envelope is identical each time
  and every output byte matches independently counted and sorted words. Report input/output hashes.
  The CLI measurement includes command dispatch, not just process creation. Word-count elapsed time
  includes the CLI and host; `wait4` peak RSS is the largest individual process in that waited
  process tree, not the sum of concurrent processes.

Distributions use the sorted upper middle sample as median and nearest-rank p95. Timings are
monotonic wall time; network throughput includes the client threads. The source revision identifies
the checkout's `HEAD`; record any uncommitted changes separately. Results describe this specific
software and machine, not other desktops, GPUs or production traffic. The benchmark makes no
before/after speedup claim: retain the JSON from both runs and compare their output hashes and
recorded conditions before tuning or claiming an improvement.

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

The [before](linux-application-reference.json) and [after](linux-application-tuned.json)
application runs use the same dataset and host binary. The after run used revision `e4ed232`
with this byte-fill change uncommitted; its CLI digest identifies the measured build. The after
run used Xvfb 21.1.26. Median server throughput was 14,993 versus 16,936 requests/s over three
rounds per run. All budgets passed; these samples are not a general performance guarantee.

`sh tests/e2e/linux-language/tune.sh` runs on any Linux machine (it is part of `make test`): it
checks the application output through `perf.sh`, requires the dataset and budgets to match the
reference, and fails for a missed budget. It prints the complete before/after distributions and
lists the machine conditions (kernel, CPU, affinity, toolchain, build) that differ from the
reference; away from the reference machine that comparison is informational only. For a strict
before/after regression comparison, run `sh tests/e2e/linux-language/tune.sh --reference-machine`
on the reference machine: it also fails when any recorded machine condition differs.
