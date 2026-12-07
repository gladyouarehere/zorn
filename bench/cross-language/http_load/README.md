# Sustained HTTP/1.1 load

`../http_load_bench.py` compares the shipped agentlang loopback HTTP example
with C++ and Rust nonblocking `poll` servers, Go `net/http`, the JDK HTTP
server, Netty, Node.js `http`, and Python. Each reference has a single-worker
and a multi-worker configuration. C++ and Rust use one or four poll loops; Go
uses `GOMAXPROCS=1` or `4`; the JDK uses one or four executor threads; Netty
uses one or four event-loop threads; Node uses one server or a four-worker
cluster; Python uses an asyncio loop or `ThreadingHTTPServer`. Go's goroutines,
the JDK's network machinery, and Python's threaded server are not fixed-size
worker pools. The runnable modes are identified rather than treated as the same
concurrency architecture.

```sh
bench/docker/run.sh test
# Choose an available CPU from `taskset -pc $$`; 1 is only an example.
bench/docker/run.sh --cpu 1 -- python3 -IB bench/cross-language/http_load_bench.py --cpu 1 > http-load.json
# Fast verification only: this is not a qualifying tail-latency measurement.
bench/docker/run.sh --cpu 1 -- python3 -IB bench/cross-language/http_load_bench.py --cpu 1 \
  --samples 8 --warmup 2 --levels 1 8 > http-smoke.json
```

The default sweeps 1, 8, 32 and 64 concurrent clients, connection close and
keep-alive, and two response bodies: `ok\n` (3 bytes) and 65,536 `x` bytes.
Every tier has 256 warmup requests and 10,000 timed requests. The driver uses
closed-loop clients with one request in flight per connection, no pipelining,
and no retries. Every response is checked for HTTP/1.1 status 200, exactly one
correct Content-Length, and an exact byte-for-byte match of the entire body.
For keep-alive it also checks that the original socket remains in use; close
responses must advertise closure. Before load, a malformed request and an
oversized header are sent separately: a 4xx response or a closed connection
counts as rejection, and the server's request counter must remain unchanged.
The servers use their own HTTP parsers and header limits; the oversized probe
exceeds all of those limits and does not claim that their limits are identical.
Warmup and timed counter deltas are both checked independently. The agentlang
host's accepted/completed/active counters are also required to drain.

DESIGN.md §10.6.21 specifies that `examples/http-server.alproj` serves `ok\n`,
closes each connection after one request, and has two peer slots. Those are
measured as shipped for the small response. Keep-alive is explicitly marked
unsupported. For the larger response the harness builds a separately labeled,
temporary derivative whose only source change is `ok_response`: it builds a
65,536-byte body using `bytes_push` for every request. It still uses the same
HTTP parser and two-slot server. This measures a different handler, not a feature
of the shipped example, and includes the cost of constructing that body.
Comparison implementations return the same payload from a prepared buffer;
these implementation choices affect results.

The JSON records request counts, counters, elapsed time, requests/s, and
nearest-rank p50, p95, p99 and p99.9 request latency in nanoseconds. It records
each latency through receipt of the full response body; validation follows the
timer and completes before the next request. Throughput includes this client
validation work. The report records
server-only CPU time from Linux `/proc` ticks as a percentage of one core.
`peak_rss_kib` is the kernel's process-lifetime high-water RSS, including
startup and warmup. For the Node cluster it is the **sum of each process's
lifetime high-water RSS**, an upper bound because those peaks need not coincide.
`peak_rss_kib_sampled` is the largest simultaneous sum sampled every 10 ms
during the timed tier; it can miss short spikes. Neither measurement subtracts
the runtime or harness footprint.

The wrapper builds every implementation in the same pinned container. The load
generator, telemetry sampler, server, and all server workers share that one CPU,
so CPU percentages and throughput include competition with the clients and do
not measure multi-core scaling. The CPU is pinned, not isolated from other host
work. Environment, source hashes, toolchain versions, agentlang IR hashes and
the start/end times accompany the results. Custom `--samples`, `--warmup`,
`--levels`, `--sizes`, `--modes`, and `--implementations` support debugging;
results below 10,000 samples are marked non-qualifying in the report.
