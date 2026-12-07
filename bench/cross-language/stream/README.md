# Binary text and HTTP request benchmarks

This matrix measures strict UTF-8 word counting and bounded HTTP request
parsing in agentlang, C (GCC and Clang), C++, Rust, Go, OpenJDK/HotSpot,
Node.js/V8, Zig, LuaJIT, and Python. All implementations build and run inside
the shared container on one pinned logical CPU. The agentlang adapter uses the
guarded benchmark host with a prebuilt cell and calls `stdlib/http` directly.
The GCC and Clang rows use the same C sources. C++ and Zig share the native launcher with
C and implement their own counting and parsing.

## Corpus and output

`corpus.py` generates inputs of exactly 64 KiB, 4 MiB, and 64 MiB from seed
`0x89eb7d`. The oracle derives expected counts and parsed fields from record metadata
as it generates the corpus. The harness independently computes SHA-256 of every complete cold,
warmup, and warm output and compares it with the oracle before accepting the
sample. Invalid vectors also check the exact exit status and enforce empty
output when the entire input must be rejected.

- **Words.** The binary text stream includes blank lines, Latin, Greek,
  Cyrillic, CJK, emoji, combining marks, a BOM scalar, and embedded NUL. The
  splitter uses the fixed Unicode White_Space set from the shipped word
  counter (U+0009–U+000D, U+0020, U+0085, U+00A0, U+1680, U+2000–U+200A,
  U+2028, U+2029, U+202F, U+205F, U+3000). Preserve case, punctuation, and
  original UTF-8 bytes. Strict validation rejects overlong forms, surrogates,
  bad continuations, truncation, and scalars above U+10FFFF before publishing
  any output. The output is `word<TAB>decimal-count<LF>` ordered by unsigned
  UTF-8 bytes.
- **HTTP.** The stream is independent records, each with a little-endian
  16-bit byte length followed by one complete request header section. Validate
  the bounded grammar in DESIGN.md §10.6.21, including CRLF, token names, the
  request target and protocol version, required HTTP/1.1 Host, duplicate Host,
  framing-header rejection, and no content after the blank line. The frame
  length lets the benchmark reject any frame longer than 8192 bytes before
  parsing it. An in-limit incomplete or malformed section returns `I<LF>`, an
  oversized frame returns `L<LF>`, and accepted sections return
  `G<TAB>target<LF>` for GET or `O<TAB>target<LF>` for other methods. Output is
  ordered by the frames' input byte offsets. A truncated framing prefix or
  payload rejects the entire file. The correctness vectors include an accepted
  8192-byte request, a rejected 8193-byte request, and invalid HTTP byte values.

## Measurement

```sh
bench/docker/run.sh test
bench/docker/run.sh --cpu 5 --io-dir /path/to/benchmark-files -- \
  python3 -IB bench/cross-language/stream_bench.py --cpu 5 > stream-results.json
```

Choose an allowed CPU and an existing directory on a host filesystem. The
runner puts fixtures and output on the `/io-work` bind mount and builds in the
container's tmpfs. For each case, `cold_cli` runs fresh prebuilt processes and
includes runtime startup, file reads, parsing, output construction and writes,
and process exit. The operating system's file cache can be warm. The report
records the rotated order and all samples. The default 11 cold rounds place
each adapter equally often in each position.

For `warm_in_process` each adapter loads the whole input once and runs the same
work repeatedly in a single process. Times include validation, parsing or
counting, sorting the word counts, and building a fresh in-memory output each
time. File I/O, process startup, and oracle verification are outside the inner
timer. The agentlang host reads directly into the cell's owned input buffer and
passes the entire input through a guarded step on each iteration. Native ports
with the C launcher use a memory stream for output. Java, JavaScript, and
Python use their strict decoders and language containers. Go validates with
`utf8.Valid`. Rust validates through `from_utf8`. C, C++, Zig, LuaJIT, and
agentlang validate while scanning the UTF-8 input. Warmup and later iterations
are recorded in order so the HotSpot, V8, and LuaJIT curves remain visible.

Wall-time summaries include median, nearest-rank p95, min, max and input
MiB/s at the median. GNU time reports peak RSS in KiB for each fresh process
and once for each warm process, including its initial input and runtime
overhead. The warm process includes all warmup and measured iterations. The
report records tool versions and flags, affinity, CPU and power data visible
from the container, filesystem type, source and fixture hashes, and output
digests. Host background load and frequency scaling can affect the timings.

## Reference run

The [raw run](../stream-reference-run.json) records all six workload-and-size
cases at revision `7f90241`. It includes 11 fresh-process samples and five
warmup plus seven measured in-process iterations per adapter and case. The
container was pinned to logical CPU 12 on an Intel Core Ultra 7 255H with
AC connected, the `powersave` governor, and `power` energy preference.
Input and output used Btrfs. Host one-minute load averages at the start
and end were 22.46 and 18.25.

The following throughputs use the median wall time for the 64 MiB inputs.

| Adapter | Words cold (MiB/s) | Words warm (MiB/s) | HTTP cold (MiB/s) | HTTP warm (MiB/s) |
| --- | ---: | ---: | ---: | ---: |
| agentlang | 25.1 | 21.5 | 36.0 | 34.4 |
| C (gcc) | 67.4 | 68.1 | 389.8 | 701.9 |
| C (clang) | 52.3 | 58.9 | 289.1 | 423.2 |
| C++ | 53.2 | 59.6 | 240.1 | 307.0 |
| Rust | 17.5 | 28.4 | 251.7 | 320.1 |
| Go | 36.3 | 65.5 | 25.2 | 22.6 |
| Java (HotSpot) | 15.8 | 34.8 | 22.0 | 56.4 |
| JavaScript (Node.js/V8) | 8.2 | 13.7 | 105.1 | 203.5 |
| Zig | 36.9 | 55.1 | 106.7 | 101.7 |
| LuaJIT | 22.7 | 29.2 | 60.6 | 60.7 |
| Python | 7.5 | 7.6 | 94.6 | 46.4 |

The 64 MiB HTTP in-process timings below show the first five iterations in
order and the median of the seven timed iterations.

| Runtime | First five iterations (ms) | Warm median (ms) |
| --- | --- | ---: |
| Java (HotSpot) | 3279.4, 1207.0, 1155.9, 1174.5, 1163.2 | 1135.4 |
| JavaScript (Node.js/V8) | 453.6, 382.9, 324.3, 290.9, 300.1 | 314.6 |
| LuaJIT | 1416.1, 1192.7, 1195.9, 1181.7, 1177.7 | 1054.2 |
