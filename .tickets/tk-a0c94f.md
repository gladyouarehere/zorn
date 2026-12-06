---
id: tk-a0c94f
type: task
status: open
priority: high
title: Add sustained multi-client HTTP/1.1 server load and tail-latency benchmark across languages
created_at: 2026-12-06T18:18:27Z
updated_at: 2026-12-06T19:55:58Z
created_by: agent
tags: benchmark, network, http, cross-language
depends_on:
---

Extend beyond bench/linux_application.py's 48-request check with a sustained loopback HTTP/1.1 load benchmark comparing examples/http-server.alproj against equivalent single-threaded and multi-worker servers in C++, Rust, Go (net/http), Java (com.sun.net.httpserver and Netty), Node.js (http), and Python.

Requirements:
- Sweep concurrency levels (1, 8, 32, 64 concurrent clients), both Connection: close and HTTP/1.1 keep-alive where supported, small (3 B) and medium (64 KiB) bodies, and malformed/oversized request rejection.
- Run >= 10,000 requests per concurrency tier after warmup; verify 100% response byte accuracy and server request counters; report req/s, p50/p95/p99/p99.9 latency, CPU utilization, and peak RSS.

## Log
- 2026-12-06T18:18:27Z [agent] created
- 2026-12-06T19:45:03Z [agent] updated
- 2026-12-06T19:55:58Z [agent] updated
