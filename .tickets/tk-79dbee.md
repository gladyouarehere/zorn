---
id: tk-79dbee
type: task
status: open
priority: high
title: Add real-time audio DSP synthesis and biquad/FIR filtering jitter benchmark across languages
created_at: 2026-12-06T18:19:41Z
updated_at: 2026-12-06T19:55:58Z
created_by: agent
tags: benchmark, sound, realtime, cross-language
depends_on:
---

Benchmark deterministic real-time audio DSP processing (48 kHz stereo, 128-frame buffers, 16-voice polyphonic FM/subtractive synth + cascaded biquad IIR + 64-tap FIR convolution) measuring both throughput and worst-case per-buffer deadline jitter (p50, p99, p99.9, max vs 2.67 ms real-time budget).

Requirements:
- Highlight agentlang's zero-GC deterministic frame times alongside C, C++, Rust, Java (G1GC/ZGC), Go, Zig, and Node.js, verifying exact PCM sample hashes against an independent oracle.

## Log
- 2026-12-06T18:19:41Z [agent] created
- 2026-12-06T19:45:03Z [agent] updated
- 2026-12-06T19:55:58Z [agent] updated
