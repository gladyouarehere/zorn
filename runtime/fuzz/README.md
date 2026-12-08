# Runtime fuzzing

libFuzzer harnesses for the parsers and decoders of `runtime/` that take
untrusted or semi-trusted bytes. Every harness is a C17 file that defines
`LLVMFuzzerTestOneInput`, compiles with the runtime's strict flags under gcc and
clang, and links the runtime archive like a test. The same object runs under
libFuzzer (`fuzz-smoke`) and under the plain replay driver `driver.c`
(`fuzz-replay` and the `test` path).

| Target | Harness | Code under test | Seeds |
|---|---|---|---|
| `json` | `fuzz_json.c` | `zorn_json_parse`, `zorn_json_parse_artifact`, the accessors and the `zorn_json_t` writer | `corpus/json/`: inputs of `tests/test_json.c`, conformance `expect.json` files |
| `reflect` | `fuzz_reflect.c` | `zorn_reflect_types_problem`, `zorn_reflect_validate`, `zorn_reflect_resolve`, `zorn_reflect_write`, `zorn_reflect_clone`, `zorn_reflect_walk_owned`, and the checkpoint codec on arbitrary verified tables | `corpus/reflect/` (generated) |
| `zornstate` | `fuzz_zornstate.c` | the checkpoint decoder `zorn_zornstate_decode` (the ticket's "state read") and encoder | `corpus/zornstate/` (generated) |
| `rpc` | `fuzz_rpc.c` | request framing and validation in `src/rpc.c` (`conn_read`, `process_lines`, `handle_line`, delivery) | `corpus/rpc/`: requests of `tests/test_rpc.c` |

## What each harness asserts

Beyond "no crash, no sanitizer report, no leak", each harness checks only what
the API documents (the comment at the top of each file is the full list):

- **json**: both parse entry points agree below `ZORN_JSON_MAX_INPUT`; a failure
  leaves the document unchanged and reports an offset within the input; the
  document can be walked through every accessor and `zorn_json_get_n` returns the
  first member of a name; writing it back with `zorn_json_t` and parsing again
  gives a structurally equal document (binary64 values compared bit for bit,
  because the writer's shortest form may read back as an integer); the writer
  quotes any bytes (well-formed UTF-8 survives exactly) and prints any binary64
  so that it reads back exactly.
- **reflect**: the input selects a RAW descriptor table (arbitrary values; field
  and variant lists allocated with exactly `count` entries, the header's
  "readable" precondition) or a BUILT table (generated with the layout rules of
  generated C). `types_problem` must name an index below the count when it
  rejects, and must accept every BUILT table. `types_problem` does not check
  struct offsets, scalar sizes or enum names, so the remaining functions run
  only on tables that also pass the harness's `layout_ok` model of the verified
  layout. A value is then materialized from the input with exactly sized owned
  buffers whose `cap` matches the allocation while lengths, generations, free
  lists, tags and UTF-8 may be invalid. On a value that validates: `write`
  succeeds with any paging and emits JSON that parses; `resolve` either fails
  with a code and a reason or yields a sub-value that validates; `clone`
  succeeds and reflects identically; the codec round-trips the value.
- **zornstate**: byte 0 picks one of five fixed tables (`fuzz_tables.h`, from
  `tests/test_zornstate.c`, plus Bytes/String/Seq<String>) and a mode: the raw
  file, a payload framed by the harness with a valid header and CRC (so that
  mutations reach the payload decoder), a frame for an anchor that differs in
  one field, or a frame with a wrong CRC. Byte 1 sets a quota or a denied
  allocation. A failure leaves both outputs `NULL` with a documented code
  (`E_OOM` only under a limit, never `E_IO`), and the decoder never reads outside
  the file. Another anchor fails with `E_CHECKPOINT_TARGET` or
  `E_CHECKPOINT_INVALID`, a wrong CRC with `E_CHECKPOINT_INVALID`. A success is a
  valid state within the quota whose encoding reproduces the file byte for byte
  (tables with handles: the decoder clears resource-token handles, so the file
  may differ there, but the re-encoding is a fixed point).
- **rpc**: the input is the byte stream of one client on a standalone
  connection. The harness compiles `src/rpc.c` into its translation unit and
  drives the connection in a single thread in the order of `rpc_main`, playing
  the cell thread with `claim`/`execute` in between. Bytes arrive through a
  nonblocking socketpair in input-derived chunks, then the stream ends. Only the
  host is replaced, by `-Wl,--wrap` (`zorn_host_request` echoes the method; the
  accessors used by `ping` and `interrupt` return fixed values). Every complete
  non-blank line of at most 1 MiB, and an unterminated non-blank last line, gets
  exactly one reply in order; a longer line gets `E_BAD_REQUEST` and the
  connection closes; each reply is `{"v":1,"id",...,"ok"}` with the request's
  string or integer id and `E_BAD_REQUEST` exactly for invalid envelopes.

## Running

From `runtime/`:

```sh
make test                         # includes: corpus check + replay of every corpus (this build)
make asan                         # the same replay under ASan+UBSan
make fuzz-replay                  # dedicated ASan+UBSan build in build/fuzz/replay-$(notdir $(CC))/
make fuzz-replay CC=clang
make fuzz-smoke                   # libFuzzer, FUZZ_SECONDS=60 per target, FUZZ_CC=clang
make fuzz-smoke FUZZ_SECONDS=20
make fuzz-replay FUZZ_STRICT=1    # also fail on known issues (see below)
make fuzz-corpus                  # regenerate corpus/zornstate and corpus/reflect
```

`fuzz-smoke` builds the runtime with `-fsanitize=fuzzer-no-link,address,undefined
-fno-sanitize-recover=all` in `build/fuzz/smoke/`, copies each checked-in corpus
to a fresh scratch directory `build/fuzz/corpus/<target>/` (the checked-in
corpus is never written), uses `json.dict` for `json` and `rpc`, writes the log
to `build/fuzz/smoke-<target>.log` and any crash, leak or timeout input to
`build/fuzz/artifacts/<target>-*`, and fails on the first one. A clang without
libFuzzer fails with a message; nothing is skipped.

A longer campaign runs the libFuzzer binary directly, for example in parallel:

```sh
make fuzz-smoke FUZZ_SECONDS=1           # builds build/fuzz/smoke/fuzz/libfuzzer-*
build/fuzz/smoke/fuzz/libfuzzer-zornstate -max_total_time=3600 -timeout=10 \
    -jobs=4 -workers=4 -artifact_prefix=build/fuzz/artifacts/zornstate- build/fuzz/corpus/zornstate
```

Interesting new inputs found that way can be minimized
(`-merge=1 NEW_DIR build/fuzz/corpus/<target>`) and added to `corpus/json/` or
`corpus/rpc/` by hand; the two generated directories are owned by
`gen_corpus.c`.

## Known issues and FUZZ_STRICT

Like the Rust side (`zorn-fuzz`), the harnesses report a finding that matches a
known open bug separately and do not fail on it unless built strict, so that
`fuzz-smoke` in CI fails only on new findings:

| Ticket | Harness | Tolerated case | Reproducer |
|---|---|---|---|
| tk-54fc62 | `rpc` | a valid request whose `method` string contains a NUL byte is dispatched by its C-string prefix (`"ping\u0000"` answers as `ping`); only the dispatch/method-identity check is skipped for such requests, every other check applies | `crashes/rpc-method-embedded-nul` |

`FUZZ_STRICT=1` (for `fuzz-replay` and `fuzz-smoke`) compiles the harnesses with
`-DZORN_FUZZ_STRICT`, which removes every tolerance; strict builds use their own
directories (`build/fuzz/replay-<cc>-strict/`, `build/fuzz/smoke-strict/`).
`fuzz-replay` always also builds `replay-rpc-strict` and checks that the
reproducer still fails it and passes the tolerant build, so the reproducer
stays honest. When the fix lands, that check fails: remove the tolerance in
`fuzz_rpc.c` (`classify`), move the reproducer into `corpus/rpc/` and drop the
row above.

## Reproducing a finding

```sh
build/fuzz/smoke/fuzz/libfuzzer-rpc build/fuzz/artifacts/rpc-crash-<sha>   # under libFuzzer
make fuzz-replay CC=gcc                                                    # builds the drivers
build/fuzz/replay-gcc/fuzz/replay-rpc build/fuzz/artifacts/rpc-crash-<sha> # under gcc ASan+UBSan
build/fuzz/smoke/fuzz/libfuzzer-rpc -minimize_crash=1 -max_total_time=60 \
    -exact_artifact_path=build/fuzz/min build/fuzz/artifacts/rpc-crash-<sha>
```

A confirmed runtime bug keeps its minimized reproducer in `crashes/<target>-<description>`
(outside the replay corpus, so that `test` stays green) until the fix moves it
into `corpus/<target>/` as a regression seed.

## The generated corpora

`gen_corpus.c` writes `corpus/zornstate/` (checkpoints of the states of
`tests/test_zornstate.c` through the real `zorn_zornstate_encode`, in every harness
mode) and `corpus/reflect/` (the tables of `tests/test_zornstate.c` and
`tests/test_reflect.c` in the RAW encoding with value bytes, rejected variants,
and BUILT inputs). It is deterministic; `make test` and `make fuzz-replay` fail
when the checked-in directories differ from its output. After changing the
generator, a table in `fuzz_tables.h` or an input encoding, run
`make fuzz-corpus` and commit the result.
