# Cross-language text workloads

`text_bench.py` runs the same byte inputs through Zorn, C++, Rust, Go, Zig,
Python, Node.js, Java `String` (UTF-16), and Java UTF-8 byte views. Each timed
operation validates the entire input strictly as UTF-8 first. Malformed input
returns `(false, 0)` before searching, slicing, iteration, or parsing. The
valid-input path includes construction of the implementation's owned text or
byte value; input file I/O and compilation are outside the timer. Zorn is
a compiled cell called under the runtime guard, and its byte input is installed
in a domain before timing. Search in Zorn calls `string_find`, which uses
the runtime's Crochemore–Perrin implementation.

Run all corpus sizes and workloads on one available CPU in the shared image:

```sh
bench/docker/run.sh --cpu 2 -- python3 -IB bench/cross-language/text_bench.py --cpu 2 > text-report.json
```

Choose a CPU from `taskset -pc $$`; CPU 2 is an example. The full run is long,
especially the instrumented Python and managed-runtime passes. For a smaller
smoke run that still builds and executes every language, use:

```sh
bench/docker/run.sh --cpu 2 -- python3 -IB bench/cross-language/text_bench.py \
  --cpu 2 --sizes 1 --rounds 1 --samples 1 --warmup 0 > text-smoke.json
```

The [verification run](../text-verification-run.json) covers the full matrix
on 7 December 2026 with one sample and no warmup. Other container work was
running concurrently. It demonstrates oracle and measurement coverage; its
timings do not establish comparative performance.

For the scoped UTF-8 validation change (`tk-aaa64e`), the guarded `validate`
step on 256 KiB of valid ASCII went from 214 to 170 µs, including construction
of the owned string. Six alternating before/after rounds on CPU 3 (GCC 16.2.1,
four warmups and eight timed steps per process) matched the oracle; the
unchanged C++ control moved by 0.2%. On valid multilingual text the medians
were 276 and 254 µs, but the paired ranges overlapped. Neither comparison is
a claim about the full parsers or about parity with C.

### Owned String construction in `validate` (`tk-ecb580`)

`text/text_attribution.py` splits the cost of the String the `validate` step
builds. It runs the real cell and labelled diagnostics on 4 KiB and 256 KiB
ASCII and multilingual text, valid and with a malformed last byte, plus the
C++ program as a native drift control. Every result must match the oracle and
stay constant across invocations:

```sh
bench/docker/run.sh --cpu 4 -- python3 -IB bench/cross-language/text/text_attribution.py --cpu 4 > attribution.json
bench/docker/run.sh --cpu 4 -- python3 -IB bench/cross-language/test_text.py TextAttributionCheckTests TextAttributionTests
```

`fresh` is the real cell and the end-to-end result. `fresh-timed` is the same
cell with each domain growth and destroy call timed in the same invocation.
`retained` is diagnostic: the host keeps the buffer the step destroys and
returns it on the next growth, as a String kept in state would. The remaining
controls are host code using the runtime helpers: `validate-only`,
`copy-only` (copy into a warm buffer), and `copy-fresh` (one exact-size
allocation, the copy into its untouched pages, and the destroy). Each process
warms up for 3 steps before timing. Minor faults are read outside the timer.

[`attribution-run.json`](attribution-run.json) (revision `eca6188`, rebased as `a409de5` with the same runtime, compiler and benchmark files; CPU 4,
GCC 16.2.1, 5 rounds × 15 samples) gives these medians for valid 256 KiB input
in µs:

| | ASCII | multilingual |
|---|---:|---:|
| `fresh`, real cell | 206.3 | 293.2 |
| `fresh-timed` total | 203.5 | 291.9 |
| ↳ 15 growth calls | 135.1 | 127.8 |
| ↳ destroy call | 5.3 | 5.0 |
| ↳ rest of the step | 62.6 | 159.0 |
| `retained` | 17.7 | 116.2 |
| `validate-only` | 12.5 | 116.6 |
| `copy-only` | 5.3 | 4.8 |
| `copy-fresh` copy (65 faults) | 104.9 | 96.2 |
| minor faults, `fresh` / `retained` | 135 / 0 | 135 / 0 |
| C++ control | 174.9 | 213.0 |

For ASCII, the growth calls take 66% of the step, the destroy 3% and the rest
31%. With retained capacity the step takes 9% of the fresh time, close to
validation plus a warm copy. Validation itself is 6% of the fresh step, so a
faster validator could save at most 12.5 µs of 206.

Most of the growth cost is fresh memory. Every domain block is its own
`mmap`, and freeing it calls `munmap` (`runtime/src/domain.c`). A fresh String
therefore touches about 135 new pages per step. Filling one exact-size 256 KiB
block takes 105 µs, compared with 5.3 µs for the same copy into warm pages.
The rest of the step covers validation and the final copy. That copy fills the
half of the last block that the last growth did not touch.

For multilingual text, validation takes 117 µs and construction takes most of
the remaining time. At 4 KiB, `fresh` takes 8.7 µs and `retained` 0.45 µs, of
which 9 growth calls take 6.0 µs. The C++ control varied by up to 1.35× between
rounds at that size, so the 4 KiB values only show the order of magnitude.

The governor was `powersave`. An earlier run with an uncommitted tree measured
all variants, C++ included, about 20% faster (C++ 140.5 µs on ASCII). Its
ASCII growth/destroy/rest shares were the same, 66/3/31%.

`--sizes` accepts distinct values from `1 16 64` MiB; `--operations`,
`--alphabets`, and `--input-cases` select subsets. Defaults cover all six
operations, ASCII and multilingual text, valid and malformed cases, and all
three sizes. Samples run in each process after its warmups; implementation order
rotates across cases and rounds. The JSON report records source and input hashes,
revision and dirty state, tool versions, execution order, each duration, median
MiB/s, process peak RSS from `wait4`, and scoped allocation counts. All
implementations must match the independent oracle on every run; a disagreement,
missing tool, failed process, missing allocation metric, or malformed result
fails the entire run. The report's peak RSS includes process startup and input
storage; it excludes the separate allocation-profiling processes.

The generator creates exact-size corpora without splitting a UTF-8 code point
or a CSV/log record. Multilingual fixtures contain Latin accents, Greek,
Cyrillic, Arabic, CJK, emoji and a combining sequence; ASCII fixtures contain
only ASCII. Malformed cases replace the final byte with `0xFF`, so validation
must inspect nearly the entire input before rejection. Tests additionally cover
overlong sequences, surrogates, out-of-range scalars and truncated sequences.
Fixtures live in the container's temporary filesystem, outside measured time.

## Operations and checksums

Lengths and search positions are UTF-8 byte offsets, and text is never
normalized. All checksums below use nonnegative integer arithmetic; the largest
specified corpus is within the exactly representable integer range of Node.js.

- **validate:** checksum is the input byte length.
- **find:** find non-overlapping occurrences of the ASCII `needle`; checksum is
  the sum of each occurrence's byte offset plus 257.
- **slice:** copy consecutive 4096-byte chunks, extending an end past UTF-8
  continuation bytes to the next boundary. Sum each copied chunk's byte length
  and first byte.
- **codepoints:** sum Unicode scalar values, treating U+0000 as ordinary data.
- **csv:** parse four fields per record using RFC 4180 quoting: commas delimit
  fields, a quoted field can contain commas or CR/LF, doubled quotes decode to
  one quote, records end in CRLF, and the final record may omit CRLF. Unquoted
  quotes, misplaced closing quotes, bare line breaks, ASCII controls other than
  quoted CR/LF, and records with another field count are rejected. Unicode
  scalar values extend RFC 4180's ASCII `TEXTDATA`. The checksum is the sum of
  all decoded field UTF-8 bytes plus 13 per field and 257 per record.
- **log:** parse `IPv4 - user [timestamp] "METHOD path HTTP/1.1" status bytes\n`.
  IPv4 has four decimal octets in 0–255; user and path are nonempty and contain
  no spaces or CR/LF; the nonempty timestamp excludes brackets and CR/LF;
  METHOD contains uppercase ASCII letters; status is three digits in 100–599;
  bytes is decimal in 0–4294967295. Each record requires a newline. Sum every
  byte of each original record, including the newline, plus 257 per record,
  13 times the status, and the byte count.

The CSV oracle uses Python's `csv.reader` after an independent structural
validator; the log oracle uses a regular expression and numeric checks. Text
oracles operate independently of the benchmark implementations. Checksums are
not cryptographic digests; fixture SHA-256 values additionally identify inputs.

## Allocation accounting

The report labels the measured scope instead of suggesting that different
runtime counters are equivalent:

| Implementation | Counted during each workload invocation |
|---|---|
| Zorn | Bytes/String domain growth calls through the host API; input installation is excluded |
| C++ | Calls to `operator new`/`new[]`, including calls by the standard library, not direct `malloc` |
| Rust | Calls to the global allocator's alloc, alloc-zeroed and realloc methods |
| Go | Change in `runtime.MemStats.Mallocs`, including other runtime allocations during the call |
| Zig | Calls to its workload allocator for owned input and copied slices |
| Python | CPython RAW, MEM and OBJ allocator calls, including realloc, reported separately; nested calls can appear in more than one domain and must not be added together |
| Node.js | V8 traced heap-object allocations with the workload kernel on the stack, including objects collected before the snapshot; native/external backing stores are outside V8's heap-object count |
| Java | JFR object-allocation events on the workload thread whose stack includes the kernel, in a separate process with `-XX:-UseTLAB`; normal timed runs retain the JVM default. The report also includes per-thread allocated bytes from the timed run |

Python, Node.js and Java use separate profiled invocations so their counters do
not affect the reported latency or RSS. The profiling runtime and settings can
change allocation behavior (particularly Java without TLABs); counts are
measurements of those stated configurations, not a claim that the runtimes use
identical allocators. The native counters are enabled during timing and have
small bookkeeping costs. The workload runner does not claim that a single
smoke run is a controlled performance study: use repeated rounds and inspect
machine load and CPU frequency before comparing measurements.
