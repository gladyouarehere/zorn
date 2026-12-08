# Structured-format parsing and serialization

This workload compares Zorn, C++, Rust, Go, Java, Node.js and CPython in the
[shared benchmark container](../../docker/README.md). Select an allowed CPU
from `taskset -pc $$` in place of `0`:

```sh
bench/docker/run.sh --cpu 0 -- python3 -IB -m unittest discover \
  -s bench/cross-language -p test_structured.py
bench/docker/run.sh --cpu 0 -- python3 -IB bench/cross-language/structured_bench.py \
  --cpu 0 --rounds 1 > structured-report.json
```

The default run covers each format at exactly 1 MiB and 16 MiB. `--sizes` and
`--formats` select a subset; `--rounds` repeats it, rotating implementation
order. Every run builds all seven implementations inside the container and
fails on a missing tool, rejected input, differing digest or missing metric.
Each sample is a fresh process, so managed-runtime startup and JIT state differ
from a warmed service. The report retains individual samples, CPU, toolchain
versions, revision and source hashes. A run alongside other work demonstrates
coverage, not controlled comparative performance.

The [verification run](../structured-verification-run.json) covers the full
matrix with one round while other work was active on the machine. It records
correctness and telemetry coverage, not a controlled performance comparison.

## Documents and correctness

The AST has two variants: a string and an ordered array of nodes. The Zorn
representation uses a payload enum and owned `Seq` and `String` values;
child and sibling indices make the tree recursive without recursive value
layouts. Reference implementations also construct full owned trees. The
generator creates deterministic, varying records inside 32 nested arrays. It
fills the last few bytes with a short string, not a long whitespace tail.

The benchmark defines these deliberately bounded document subsets:

- **TOML:** one `value` assignment whose value is a nested array or quoted
  string, with comma separators and ordinary whitespace.
- **YAML:** flow arrays and double-quoted strings, with comma separators and
  ordinary whitespace. These particular documents are also valid JSON.
- **XML:** `<array>` elements containing arrays and `<string>` elements;
  strings decode the five predefined XML entities. There are no attributes,
  namespaces, comments, DTDs or mixed content.
- **S-expressions:** parenthesized lists and quoted strings separated by
  whitespace.

Text is ASCII. The quoted formats decode `\\`, `\"`, `\n`, `\r` and `\t`;
XML uses the five predefined entities and permits tabs and line feeds in text.
Carriage returns in XML text are outside this workload's subset.
This is a benchmark of these document subsets, not a claim of full format
conformance. No I/O is inside either timed phase.

The independent fixture generator constructs the tree first and serializes
it to both the selected canonical format and a common canonical S-expression.
The input has noncanonical whitespace. Each implementation must parse every
node, serialize its tree to both representations, and match the oracle's two
SHA-256 digests. The runner parses the resulting canonical document again and
checks both digests a second time. Tests also vary node order, text and empty
lists, exercise escapes and reject truncated or malformed input. Passing by
copying input, counting nodes, or skipping parts of the tree does not satisfy
these checks.

## Measurements

Parse throughput uses input bytes and serialization throughput uses canonical
output bytes. Each phase has a separate monotonic duration; input loading,
the byte-preserving conversion to a host string in Java, Node.js and Python,
the common-AST serialization, digesting, file output, and round-trip check
are outside those durations. Peak RSS is `wait4`'s process high-water mark;
it includes startup, input, the AST and the untimed output/verification work.

Allocation counts are reported per phase with their scopes. They do not have
equivalent meanings across runtimes:

| Implementation | Counted allocations |
|---|---|
| Zorn | Bytes/String and Seq domain growth calls |
| C++ | Calls to `operator new` / `new[]` |
| Rust | Global allocator `alloc`, `alloc_zeroed` and `realloc` |
| Go | Process-wide `runtime.MemStats.Mallocs` delta |
| Python | CPython RAW, MEM and OBJ allocator calls including realloc; domains overlap and must not be added |
| Node.js | V8 traced heap-object allocations with the kernel on the stack; external backing stores are excluded |
| Java | JFR object-allocation events on the workload thread with the kernel on the stack, using `-XX:-UseTLAB` |

The native counters run during timing. Python, Node.js and Java use separate
profiled processes; those counters and their RSS are excluded from the timed
result. Java also reports per-thread allocated bytes in the timed process.
Profiling changes allocation behavior, particularly for Java with TLABs
disabled. All profiled outputs are checked against the same oracle.
