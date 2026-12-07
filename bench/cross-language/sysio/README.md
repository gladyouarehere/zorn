# Process, pipe, poll fan-in and Unix RPC benchmark

`../sysio_bench.py` measures four Linux systems primitives in agentlang, C,
Rust, Go, Java, and Python:

| Workload | What is timed | Tiers |
|---|---|---|
| `spawn` | start `child exit K` COUNT times, at most INFLIGHT running, and reap each one | in flight 1, 8, 16; 1,000 children per round |
| `pipe-read` | spawn `child source N` and read N bytes from its stdout, checksumming every byte | 1, 8, 64 MiB |
| `pipe-write` | spawn `child sink` and write N pattern bytes to its stdin; the sink checksums them | 1, 8, 64 MiB |
| `fanin` | loopback TCP echo server; the driver keeps one 64-byte message in flight on every connection | 16, 64, 256 connections; 100,000 messages |
| `rpc` | Unix domain NDJSON server; the driver keeps one request in flight per client | `ping` and `state`; 1 and 8 clients; 20,000 requests |

```sh
bench/docker/run.sh test
# Choose an allowed CPU with `taskset -pc $$`; 5 is only an example.
bench/docker/run.sh --cpu 5 -- python3 -IB bench/cross-language/sysio_bench.py --cpu 5 > sysio.json
# Quick, non-qualifying check of one implementation:
bench/docker/run.sh --cpu 5 -- python3 -IB bench/cross-language/sysio_bench.py --cpu 5 \
  --implementations C --rounds 1 --spawn-count 50 --pipe-mib 1 --fanin-messages 2000 \
  --fanin-warmup 300 --rpc-requests 500 --rpc-warmup 50
```

The harness pins itself and everything it starts (implementation, children,
process broker, driver) to the one CPU given by `--cpu`. All implementations are
built in the same container. Every timed round is preceded by `--warmup-rounds`
(default 1) untimed rounds in the same process; the report gives every round, the
median, minimum and maximum of the timed rounds, and the throughput at the median.

## Correctness checks

- **Exit statuses.** Child `i` of a spawn round runs `child exit <i % 251>`; every
  implementation checks each status and reports `exit_sum`, compared with
  `sum(i % 251)`.
- **Bytes and checksums.** The pattern byte at stream offset `i` is
  `(i * 167 + 13) % 251`. The receiver of a pipe stream computes `s1 += byte;
  s2 += s1` over unsigned 64-bit integers, which cannot wrap at 64 MiB. The
  harness compares the count, `s1` and `s2` with a closed-form oracle. The fan-in
  driver compares every echoed byte with what it sent and the server's echoed
  byte counter with the exact expected total.
- **Descriptors and processes.** The harness records the open descriptors of
  every implementation process (and of the agentlang host and its process broker)
  when it reports ready. After the work it requires the same descriptors again,
  allowing only an epoll or eventfd instance that a language runtime opens once
  (Go's netpoller starts on the first pipe); those are listed under `runtime_fds`.
  Pipes, sockets and pidfds must all be closed. The process must have no child
  process at all (no zombie and no unreaped child), and after it exits no process
  may remain in its session.
- **RPC replies.** The driver checks that each reply is a single JSON object with the
  request's `id`, `"ok":true` and a `pid` (ping) or `value` (state) member. Before
  the load, the harness compares each server's `ping` result fields and its whole
  `state` result with the agentlang host.

## Implementations

agentlang runs `sysio.al` as a cell in the production `agentlang-host` with
`--grant args,clock,poll,process,tcp`. The process modes use
`runtime/tools/agentlang_process`, the broker of DESIGN.md §10.6.22. The broker
gives each child an empty environment and three pipes. The cell has no readiness
notification for a child, so while one is in flight every step requests the next
step at once with `al_poll_wait(0)`. That busy loop shares the pinned CPU with the
children and the broker. The broker serves at most 16 children. A start can fail
before it reaches the broker, or the broker can refuse it with `-EBUSY`, which can
also arrive as `-ECONNRESET` or as a closed connection (`-EPIPE`). The cell starts
such a child again and counts it in `broker_retries.busy_retries` or
`broker_retries.start_retries`. A pipe round whose broker connection closes without
the exit status, even after a complete and verified stream, is started again with a
fresh clock and counted in `broker_retries.pipe_restarts`. The fan-in cell waits in
`al_poll_wait` on one-shot TCP watches. It handles at most 255 connections: a cell
has 256 resource slots and the listener holds one (DESIGN.md §10.6.10). The
256-connection tier is therefore reported as `unsupported`. For RPC, the host's own
Unix control socket (DESIGN.md §8.2) answers. Its RPC thread answers `ping`; the cell
thread answers `state` while the cell waits in `al_poll_wait`.

The comparison programs are `sysio.c` (C, GCC `-O2`), `sysio.rs` (Rust,
`rustc -C opt-level=3`, standard library only), `sysio.go` (Go), `SysIo.java`
(OpenJDK), and `sysio.py` (CPython). `child.c` and `driver.c` are shared
by all of them and built with GCC `-O2`.

## Implementation protocol

Every comparison program takes the workload as its first argument and talks to
the harness over stdin/stdout, one line per message, flushing each line.

```text
PROG spawn CHILD COUNT INFLIGHT ROUNDS
PROG pipe-read CHILD BYTES ROUNDS
PROG pipe-write CHILD BYTES ROUNDS
PROG fanin
PROG rpc SOCKET_PATH
```

**One-shot modes** (`spawn`, `pipe-read`, `pipe-write`): after setup, print
`READY`, then wait for the line `go`. Run ROUNDS rounds, timing each with a
monotonic clock, and print one JSON object, `{"rounds":[ROUND, ...]}`. Then read
stdin until the line `exit` or EOF and exit 0. Any failed check exits nonzero with
a message on stderr.

- `spawn` round: `{"count":COUNT,"exit_sum":S,"elapsed_ns":T}`. Start child `i`
  (0-based in each round) as `CHILD exit <i % 251>`, with `argv[0]` = CHILD and
  no shell or PATH lookup. Give it an **empty environment** and three **new pipes**
  as stdin, stdout and stderr, and no other inherited descriptor. Close the
  parent's stdin write end right after the start. Keep the children in a FIFO
  queue. While fewer than INFLIGHT are running and children remain, start the
  next one. Otherwise wait (blocking) for the oldest, check that it exited normally
  with `i % 251`, and close its stdout and stderr read ends. The time runs from
  before the first start to after the last reap.
- `pipe-read` round: `{"bytes":N,"s1":..,"s2":..,"elapsed_ns":T}`. Start
  `CHILD source BYTES` as above and close its stdin. Read stdout to EOF with reads of at
  most 65,536 bytes into a reused buffer, updating `s1`/`s2` for every byte. Reap
  the child (exit 0) and close its descriptors. The time covers start to reap.
- `pipe-write` round: same object. Start `CHILD sink` and write BYTES pattern bytes
  to its stdin, in writes of at most 65,536 bytes taken from a buffer of the
  pattern; offset `p` of the stream is `buf[p % 251]`. Close stdin. Read stdout to
  EOF and parse `COUNT S1 S2\n`, reporting those numbers. Reap the child (exit
  0). The time covers start to reap.

**`fanin`**: listen on `127.0.0.1` port 0 with a backlog of at least 1,024 and
print `READY <port>`. Accept every connection; echo every byte back; when a
connection reaches EOF or fails, close it. Read up to 65,536 bytes at a time and
write all of them back before reading that connection again, waiting for
writability on a short write. Handle stdin in the same loop (or a thread):
`stats` prints `{"connections":ACCEPTED_TOTAL,"bytes":ECHOED_TOTAL}`; `exit`
closes every socket and exits 0. C, Rust and Python use one thread with `poll(2)`
(Rust through a `libc` FFI declaration; Python with `select.poll`). Go uses a
goroutine per connection on its netpoller. Java uses one thread with a NIO
`Selector`.

**`rpc`**: bind a Unix stream socket at SOCKET_PATH, listen with a backlog of at
least 1,024, and print `READY`. Serve any number of concurrent, persistent
connections. Each request is one line of at most 1 MiB, parsed as JSON: Python's
`json`, Go's `encoding/json`, and a hand-written parser in C, Rust and Java,
which have no standard JSON library. Answer each line with one line, in the
connection's order:

```text
{"v":1,"id":ID,"ok":true,"result":{"pid":PID,"cell_name":"sysio","status":"running","step_running_ms":0,"queued":0}}
{"v":1,"id":ID,"ok":true,"result":{"type":"u8","type_hash":"72f1b3ffb15d9f65887dc400266e5d186b402d393038ad59b1a2004253c247fe","value":4,"truncated":false}}
```

The first answers `"method":"ping"`. The second answers `"method":"state"` with
`"params":{"path":"mode"}`; another path is an `E_PATH_INVALID` error. An unknown
method gets an `E_UNKNOWN_METHOD` error. A line that is not one JSON object with
`"v":1`, a string `id`, a string `method` and an object `params` gets
`E_BAD_REQUEST` with `"id":null`. Member order and whitespace are free. `ID`
echoes the request's id string. Count every answered line. `stats` on stdin prints
`{"requests":COUNT}`; `exit` closes every socket, unlinks SOCKET_PATH and exits 0.
C, Rust and Python serve from one thread with `poll(2)`, Go uses a goroutine per
connection, and Java a thread per connection.

## Limits of the comparison

The pinned CPU is shared by the load driver, the server, children and the
agentlang broker, so the figures include that competition and are not multi-core
scaling numbers. The CPU is pinned, not isolated. Background load on the host
moves these short system-call-bound timings; the report records the load average
at the start and end. agentlang's process modes go through the broker, so the
broker's extra process per child, its Unix socket and descriptor passing are part
of the measured cost; the comparison programs fork and exec directly. agentlang's
RPC server is the host control plane; the comparison servers implement the same
two replies.
