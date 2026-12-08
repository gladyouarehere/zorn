# Binary wire-codec benchmark

This benchmark compares bounded **pure-language** codecs on a stream of records:
`{id: uint32, text: UTF-8, values: [uint32; 3]}`. The internal fixture is a
sequence of records, each with a four-byte big-endian id, a four-byte
big-endian text length, the text bytes and three big-endian `uint32` values.
The generator produces deterministic 1, 16 and 64 MiB inputs with multilingual
text and varying integers. Input preparation, compilation, output verification,
and process startup are outside the timed interval. Encoding and decoding are
separate operations. Both parse and validate their input, including UTF-8,
inside the timer. Every result must equal the independent expected byte stream;
its SHA-256 is recorded for each sample.

The supported profiles deliberately represent the same schema; they are not
general-purpose parsers and do not claim to support every valid protocol message.
In particular, decoders reject unknown fields, reordered keys, alternate integer
encodings, and nonminimal lengths rather than ignoring them. An empty stream is
valid; a partial record or frame is not. All length checks precede slicing or
allocation, and every decoded text must be well-formed UTF-8, including inside
WebSocket binary payloads. The profiles are:

* **Protobuf**: each record is prefixed by its unsigned varint byte length.
  The message contains `uint32 id = 1`, `string text = 2`, and packed
  `repeated uint32 values = 3`, in that order. Exactly three values are required.
* **MessagePack**: a three-entry map, in the order `id`, `text`, `values`;
  values is a three-element array. Integers and text lengths use their shortest
  applicable representations.
* **CBOR**: the same map and array, definite length and preferred serialization
  with the same key order. All strings are UTF-8 text strings.
* **WebSocket**: one final masked client binary frame per record, no extensions;
  the payload is the internal fixture record above. The deterministic encoder
  uses mask `12 34 56 78`; decoders accept any mask. The length encoding is
  minimal as required by RFC 6455, and the decoded payload must contain exactly
  one complete record. This measures masking and framing, not a connection,
  handshake, fragmentation, or control frames.

Malformed-input tests include every nonempty proper prefix of a frame, invalid
UTF-8 (overlongs, surrogates, out-of-range scalars and incomplete sequences),
overflow and truncation of varints and lengths, invalid tags, array sizes and
WebSocket flags/masks. Per-implementation tests must demonstrate rejection,
not merely check successful roundtrips.

The wire formats are defined by the [Protobuf encoding guide](https://protobuf.dev/programming-guides/encoding/),
[MessagePack specification](https://github.com/msgpack/msgpack/blob/master/spec.md),
[RFC 8949](https://www.rfc-editor.org/rfc/rfc8949), and
[RFC 6455](https://www.rfc-editor.org/rfc/rfc6455).

## Running

Select an allowed CPU from `taskset -pc $$`, replacing `5` below. The full
run uses 1, 16 and 64 MiB inputs and measures both directions of all four
formats in the shared image:

```sh
bench/docker/run.sh --cpu 5 -- python3 -IB bench/cross-language/wire_bench.py --cpu 5 > wire-report.json
```

A shorter run still builds and exercises all nine implementations:

```sh
bench/docker/run.sh --cpu 5 -- python3 -IB bench/cross-language/wire_bench.py \
  --cpu 5 --sizes 1 --warmup 0 --samples 1 > wire-smoke.json
```

`--formats`, `--modes`, `--sizes`, `--warmup`, `--samples`, and `--rounds`
select the matrix and repetitions. The runner rotates implementation order,
checks every result against an independently generated expected byte stream,
and records the expected and verified SHA-256, source hashes, tool versions,
revision, CPU, all durations and median input throughput. Each implementation
compares its output to the full expected bytes after each warmup and timed
sample; a mismatch or failed process stops the run. Timed Zorn calls execute
under the normal runtime guard with `Bytes` supplied by the host. The Zig
codec is Zig code linked to the C timing launcher. Buffer allocation strategies
differ between ports and are included in measurements: C, C++, Zig and Zorn
retain output capacity across samples, whereas several other ports allocate
fresh outputs. C++ compiles the same portable implementation as C, so those two
results compare their compilers rather than an idiomatic C++ container design.
This is a bounded codec benchmark, not a production library or full
interoperability test. Run `bench/docker/run.sh test` for the whole adapter
suite without skipped cases.

The [verification run](../wire-verification-run.json) covers all sizes and
implementations with one sample and no warmup. Other container workloads ran
concurrently. It establishes byte agreement and coverage; its timings do not
establish comparative performance.
