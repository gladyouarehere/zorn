---
id: tk-a0c94f
type: task
status: done
priority: high
title: Add sustained multi-client HTTP/1.1 server load and tail-latency benchmark across languages
created_at: 2026-12-06T18:18:27Z
updated_at: 2026-12-07T02:52:11Z
created_by: agent
tags: benchmark, network, http, cross-language
depends_on:
---

Extend beyond bench/linux_application.py's 48-request check with a sustained loopback HTTP/1.1 load benchmark comparing examples/http-server.alproj against equivalent single-threaded and multi-worker servers in C++, Rust, Go (net/http), Java (com.sun.net.httpserver and Netty), Node.js (http), and Python.

Requirements:
- Sweep concurrency levels (1, 8, 32, 64 concurrent clients), both Connection: close and HTTP/1.1 keep-alive where supported, small (3 B) and medium (64 KiB) bodies, and malformed/oversized request rejection.
- Run >= 10,000 requests per concurrency tier after warmup; verify 100% response byte accuracy and server request counters; report req/s, p50/p95/p99/p99.9 latency, CPU utilization, and peak RSS.

## Container verification
Run `bench/docker/run.sh test` (zero skips) and the affected workload via `bench/docker/run.sh --cpu N -- COMMAND ...`. Build and run agentlang and all comparison languages in that same container. Add missing SDKs and dependencies to `bench/docker/Dockerfile` in this ticket, not to the host.

## Log
- 2026-12-06T18:18:27Z [agent] created
- 2026-12-06T19:45:00Z [agent] updated
- 2026-12-06T19:55:59Z [agent] updated
- 2026-12-06T23:06:38Z [codex] updated
- 2026-12-07T02:07:09Z [herdr-tk-a0c94f] claimed (ttl=1h)
- 2026-12-07T02:08:17Z [herdr-tk-a0c94f] note: DESIGN.md §10.6.21 specifies the shipped example always sends a 3-byte body and closes after one request, while this ticket also requests 64 KiB and keep-alive. The benchmark will measure the shipped example as specified, report its unsupported keep-alive case explicitly, and use a separately identified benchmark-only derivative for the 64 KiB response; the comparison servers will support both sizes and connection modes. This preserves the example contract without claiming unsupported behavior.
- 2026-12-07T02:20:54Z [herdr-tk-a0c94f] heartbeat (ttl=1h)
- 2026-12-07T02:23:05Z [herdr-tk-a0c94f] note: Implemented the HTTP load driver and C++, Rust, Go net/http, JDK, Netty, Node and Python adapters in the registered worktree. Initial shared-container suite passed 66 tests with no skips; short cross-language probes covered both payload sizes and supported connection modes. Full 10,000-request sweep and the suite including the new tests are running; no integration or completion recorded yet.
- 2026-12-07T02:44:07Z [herdr-tk-a0c94f] note: HTTP implementation is committed as f065d29 and b722963, pushed to both ticket remotes, and the branch includes main through 0a026fb (merge 00834ed). The focused HTTP suite and 64-client all-language smoke passed; the 10,000-request sweep and the complete latest-branch Docker suite remain in progress. Do not mark done until both complete and main is integrated.
- 2026-12-07T02:52:11Z [herdr-tk-a0c94f] done: Integrated a197ac201f254100c1cd4f5d6c381508d32de634 into main on both remotes. bench/docker/run.sh test --cpu 2 passed 79 tests with zero skips; the full bench/docker/run.sh --cpu 13 HTTP load sweep passed 232 tiers and 2,320,000 timed requests; 64-client all-language smoke passed.
