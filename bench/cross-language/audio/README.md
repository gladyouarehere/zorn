# Stereo DSP callback benchmark

Choose an allowed Linux CPU from `taskset -pc $$`. Build and run all nine
configurations in the shared benchmark image.

```sh
bench/docker/run.sh test
bench/docker/run.sh --cpu 5 -- python3 -IB bench/cross-language/audio_bench.py --cpu 5 > audio-dsp.json
```

The runner compares agentlang, C17, C++17, Rust, Java with G1GC and ZGC, Go,
Zig, and Node.js. Agentlang uses its regular C backend with GCC and guarded
cell entry on the benchmark host. GCC and G++ compile the same scalar baseline
at `-O2`. Rust uses `opt-level=2`, Zig uses `ReleaseFast`, and the managed
runtimes use their normal optimization settings with the named Java collectors.

## Signal and oracle

Each callback writes 128 stereo frames at a nominal 48 kHz. Sixteen
continuously running voices use triangle modulators to vary the carrier phase
increments. The carrier mixes triangle and sawtooth waveforms. A linear pan
mix feeds two cascaded low-pass biquads and a symmetric 64-tap triangular FIR
on each channel. Oscillator phases, biquad delays, and FIR history carry over
between callbacks. Fixed-point arithmetic specifies the rounding at every
stage, and the final output saturates to signed 16-bit PCM.

The Python oracle derives modulator phase from the absolute sample index and
uses direct-form I biquads and a delay deque. The timed implementations use
transposed direct-form II and a ring. The runner checks the size and SHA-256
of every measured PCM stream in signed 16-bit little-endian L/R order. The
warmup advances the same DSP state used in the measured window.

## Reading the report

By default, each port runs twice in fresh processes, with the second round in
reverse order. Each run has 1,024 warmup buffers and 4,096 measured buffers.
Use `--warmup`, `--buffers`, and `--rounds` to change those counts. The
report records median delivered stereo frames per second across runs, the
multiple of 48,000 frames per second, and nearest-rank p50, p99, p99.9, and
maximum callback wall time. Reported latencies pool every measured callback.
Per-run statistics include the same latency metrics.

Each callback is timed in process with a monotonic wall clock. Throughput
covers the entire unpaced render loop, including timing and copying each
buffer into preallocated capture storage. File writes, hashing, warmup,
process startup, and builds are outside the measured interval. Compare
callback times with the 128/48,000 second deadline (about 2.67 ms) using
the miss count and worst headroom. The callback timings include preemption
during rendering. They measure service-time jitter under continuous load.
Audio-device I/O and periodic wake-up latency are outside the measurement.

The DSP state and capture storage are preallocated for every port. Agentlang
runs with its usual safety checks and zero tracing GC. The observed tails
reflect each complete runtime and the system scheduler. A deadline miss is
recorded in the report. Build, run, protocol, and PCM verification failures
fail the benchmark.
