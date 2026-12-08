---
id: tk-7ef1c2
type: task
status: open
priority: medium
title: Add binary wire-protocol codec benchmark (MessagePack, CBOR, Protobuf varint, WebSocket framing)
created_at: 2026-12-06T18:19:41Z
updated_at: 2026-12-08T00:51:34Z
created_by: agent
tags: benchmark, bytes, protocol, cross-language
depends_on:
---

Benchmark pure-language binary encoding and decoding of structured records over Bytes: varint/Protobuf wire format, MessagePack/CBOR maps+arrays, and RFC 6455 WebSocket masking+framing across 1 MiB to 64 MiB deterministic streams.

Requirements:
- Enforce full bounds, truncation, and UTF-8 string validation on every decoded frame (including adversarial malformed-frame rejection cases).
- Compare Zorn against C, C++, Rust, Java, Go, Zig, Node.js, and Python with exact byte-digest verification.

## Container verification
Run `bench/docker/run.sh test` (zero skips) and the affected workload via `bench/docker/run.sh --cpu N -- COMMAND ...`. Build and run Zorn and all comparison languages in that same container. Add missing SDKs and dependencies to `bench/docker/Dockerfile` in this ticket, not to the host.

## Log
- 2026-12-06T18:19:41Z [agent] created
- 2026-12-06T19:45:00Z [agent] updated
- 2026-12-06T19:55:59Z [agent] updated
- 2026-12-06T23:06:39Z [codex] updated
- 2026-12-08T00:51:34Z [claude] updated
