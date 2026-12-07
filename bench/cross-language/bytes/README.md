# Cross-language byte workloads

`bytes_bench.py` measures pure implementations of SHA-256, IEEE CRC32,
32-bit FNV-1a and an LZ4 raw-block compression/decompression roundtrip.
The implementations are agentlang, C, C++, Rust, Java, Go, Zig, Node.js,
LuaJIT and Python. No measured hash, checksum or compression operation calls
an external crypto or compression library. Python's `hashlib` and `zlib` are
used only by the independent verification harness, outside the measurements.
LuaJIT uses FFI byte arrays as storage and `clock_gettime` for timing; its
algorithms are written in Lua. The Zig functions use the C timing launcher.

The fixture repeats a deterministic 4096-byte block containing 2048 bytes from
a fixed LCG followed by 32 runs of 64 bytes. All implementations receive the
same exact bytes. The default sizes are 1, 16 and 64 MiB. The input is prepared
and read outside the timer; compilation and process startup are also excluded.
Each timed invocation hashes the whole input, computes a table-driven CRC32
(including table construction), computes FNV-1a, or compresses and then
decompresses the entire input. The LZ4 encoder uses a 4096-slot hash table,
greedy four-byte matches and offsets up to 65535; it produces a standard raw
block, not a framed LZ4 file. The last five bytes are literals and the final
match begins at least 12 bytes before the end. This is a deliberately small
LZ4-style encoder and is not intended as a production compression library.

Every warmup and timed sample checks its result after the timer. Digest results
must equal the independently computed complete digest; decompression must equal
the entire original byte buffer. The harness independently decodes the emitted
LZ4 block after each language process and checks the full bytes again. Tests
also use the NIST SHA-256 vectors for empty input, `abc`, and the two-block
`abcdbc...nopq` input, and one million `a` bytes; IEEE CRC32's `123456789` check value; RFC FNV-1a vectors;
padding boundaries; long runs; repeated non-run patterns; and malformed LZ4
blocks. A mismatch, invalid sample, missing tool, or failed process fails the
run.

The agentlang host installs `Bytes` before timing and uses the runtime guard.
Some native ports reserve output buffers before timing or retain capacity across
samples; Python allocates new bytearrays on each compression invocation. The
results include these language-specific allocation choices. Python and Node.js
format digest strings inside their measured hash functions; the other ports
format them after the timer. The report records revision, dirty status, source
and fixture SHA-256 hashes, tool versions, execution order, all sample times,
median throughput, and compressed sizes. It is not a security or production
codec comparison.

Run the whole matrix pinned to one available CPU in the shared image (replace
`2` with a CPU from `taskset -pc $$`):

```sh
bench/docker/run.sh --cpu 2 -- python3 -IB bench/cross-language/bytes_bench.py --cpu 2 > bytes-report.json
```

A shorter run still builds and exercises every language and operation:

```sh
bench/docker/run.sh --cpu 2 -- python3 -IB bench/cross-language/bytes_bench.py \
  --cpu 2 --sizes 1 --warmup 0 --samples 1 > bytes-smoke.json
```

`--sizes` selects distinct values from `1 16 64` MiB, and `--operations`
selects from `sha256 crc32 fnv1a lz4`. The pure Python SHA-256 implementation
makes full-size runs particularly long. Run all cross-language tests, with no
skips, using `bench/docker/run.sh test`.
