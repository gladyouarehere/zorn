---
id: tk-79dbee
type: task
status: done
priority: high
title: Add real-time audio DSP synthesis and biquad/FIR filtering jitter benchmark across languages
created_at: 2026-12-06T18:19:41Z
updated_at: 2026-12-07T05:05:03Z
created_by: agent
tags: benchmark, sound, realtime, cross-language
depends_on:
---

Benchmark deterministic real-time audio DSP processing (48 kHz stereo, 128-frame buffers, 16-voice polyphonic FM/subtractive synth + cascaded biquad IIR + 64-tap FIR convolution) measuring both throughput and worst-case per-buffer deadline jitter (p50, p99, p99.9, max vs 2.67 ms real-time budget).

Requirements:
- Highlight agentlang's zero-GC deterministic frame times alongside C, C++, Rust, Java (G1GC/ZGC), Go, Zig, and Node.js, verifying exact PCM sample hashes against an independent oracle.

## Container verification
Run `bench/docker/run.sh test` (zero skips) and the affected workload via `bench/docker/run.sh --cpu N -- COMMAND ...`. Build and run agentlang and all comparison languages in that same container. Add missing SDKs and dependencies to `bench/docker/Dockerfile` in this ticket, not to the host.

## Log
- 2026-12-06T18:19:41Z [agent] created
- 2026-12-06T19:45:00Z [agent] updated
- 2026-12-06T19:45:03Z [agent] updated
- 2026-12-06T19:55:58Z [agent] updated
- 2026-12-06T19:55:59Z [agent] updated
- 2026-12-06T23:06:39Z [codex] updated
- 2026-12-07T04:42:18Z [swarm/codex] claimed (ttl=30m)
- 2026-12-07T04:43:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T04:44:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T04:45:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T04:46:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T04:47:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T04:48:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T04:49:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T04:50:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T04:51:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T04:52:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T04:53:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T04:54:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T04:55:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T04:56:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T04:57:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T04:58:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T04:59:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T05:00:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T05:01:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T05:02:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T05:03:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T05:04:18Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T05:05:03Z [agent] done: be25ee994e55 Implemented the 48 kHz stereo fixed-point DSP benchmark across nine configurations. It times 128-frame callbacks for a 16-voice FM synth, two biquads and a 64-tap FIR per channel, reports throughput and deadline jitter, and checks all measured PCM against an independent SHA-256 oracle. The pinned Docker run on CPU 8 verified 8,192 buffers per configuration with zero deadline misses. Agentlang rendered 5.19 million stereo frames/s with p50, p99, p99.9 and max callback times of 24.4, 28.5, 36.4 and 44.7 microseconds. The full Docker suite passed 113 tests with zero skips on integration snapshot 602ab43. The wrapper's four audio tests and a pinned workload also passed against the assigned worktree base 3fa4702 using the same Docker image.
- 2026-12-07T05:05:03Z [swarm/codex] heartbeat (ttl=30m)
