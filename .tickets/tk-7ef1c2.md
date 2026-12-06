---
id: tk-7ef1c2
type: task
status: open
priority: medium
title: Add binary wire-protocol codec benchmark (MessagePack, CBOR, Protobuf varint, WebSocket framing)
created_at: 2026-12-06T18:19:41Z
updated_at: 2026-12-06T19:55:58Z
created_by: agent
tags: benchmark, bytes, protocol, cross-language
depends_on:
---

Benchmark pure-language binary encoding and decoding of structured records over Bytes: varint/Protobuf wire format, MessagePack/CBOR maps+arrays, and RFC 6455 WebSocket masking+framing across 1 MiB to 64 MiB deterministic streams.

Requirements:
- Enforce full bounds, truncation, and UTF-8 string validation on every decoded frame (including adversarial malformed-frame rejection cases).
- Compare agentlang against C, C++, Rust, Java, Go, Zig, Node.js, and Python with exact byte-digest verification.

## Log
- 2026-12-06T18:19:41Z [agent] created
- 2026-12-06T19:45:03Z [agent] updated
- 2026-12-06T19:55:58Z [agent] updated
