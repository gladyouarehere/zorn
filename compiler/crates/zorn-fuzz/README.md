# zorn-fuzz

Fuzzing and property testing for the Zorn front end (`zorn-syntax`, `zorn-ir`, `zorn-check`). It
uses no external crates and runs on the stable toolchain, so there is no `cargo-fuzz` and no
coverage instrumentation. The mutation engine and its PRNG (splitmix64) are deterministic: the
same seed and corpus produce the same inputs in the same order.

## Targets

Every target takes raw bytes. A violated property is a finding, and so is a panic. Each finding
message has the form `<key> | <details>`; the key classifies the finding.

These properties apply to every diagnostic of every target (DESIGN.md §8.4):

- its code is registered in `DIAG_CODES` of `zorn-syntax`, `zorn-ir` or `zorn-check`
- its message is not empty
- its span and the span of every fix name a known source and satisfy `start <= end <= len`
- the span lies on character boundaries, and for UTF-8 input its 1-based line and Unicode-scalar
  column match its byte offsets
- in the `syntax` (`parse_program`) and `check` targets, the diagnostics of a run are in source
  order: span starts never decrease

| Target | Input | Checks |
|---|---|---|
| `syntax` | any bytes | `lex`, `parse_program`, `parse_stmts` and `parse_expr` do not panic. Token spans stay in bounds. `parse_program` returns a program exactly when it reports no diagnostics. For an accepted program, `fmt_program` output re-parses without diagnostics to an equal AST, and formatting it again changes nothing. This is the guarantee of `zorn-syntax/tests/roundtrip.rs` (DESIGN.md §2, layer 2). |
| `check` | a program | Runs the `check` pipeline of `zorn-cli/src/pipeline.rs`: parse, `zorn_ir::lower`, then `zorn_check::check_program` with `Platform::base()` and default options when lowering reports no errors. Checking twice gives byte-identical diagnostics (as JSON) and equal elaborated IR. |
| `ir` | a program | When the program verifies: `zorn_ir::finalize` succeeds (the CLI reports a failure here as `E_INTERNAL`). Two finalizations give the same `ir.json` and `ir_hash`. `emit` matches `finalize`. `zorn_ir::parse(ir.json)` succeeds and finalizes to the same `ir.json`, `ir_hash` and rendered source. Four byte-level or JSON-tree mutants of that `ir.json`, derived from the input, are decoded: `parse` must not panic, and an accepted mutant re-emits to bytes that parse and re-emit identically. |
| `patch` | a selector line, then a patch template | Live programs are the `tests/conformance/patch/*/base.zorn` that verify, rebuilt from their `ir.json` as the CLI does. The first line names a case directory; any other first line selects one by hash. The rest becomes the patch after `{{ir_hash}}` and `{{type_hash:Name}}` substitution, as in the patch conformance tests. A template with an unknown type stays as written. `verify_patch` runs with the base's caps as granted caps and `expect.json`'s `request.grant` as extra grants. Checks: it does not panic, it returns a merged program when it reports no errors, two runs give the same diagnostics and merged `ir.json`, and the live IR is unchanged. A merged program decodes back to its `ir_hash`. Spans may address `patch.zorn` or the canonical live source (`<live:cell@hash>`, `source.zorn`). |

Every execution runs on a thread with an 8 MiB stack. That is the main-thread stack the
`zorn` CLI runs its pipeline on, so deep recursion behaves as it does in the CLI.

## Corpus

The seeds come from the conformance corpus. Pass `--corpus DIR` to use a different
`tests/conformance` root.

| Target | Conformance seeds | Checked-in seeds |
|---|---|---|
| `syntax` | `.zorn` files under `syntax/`, `check/`, `run/` and `patch/` | `corpus/syntax/` |
| `check` | `.zorn` files under `check/` and `run/`, plus `patch/*/base.zorn` | `corpus/check/` |
| `ir` | `.zorn` files under `check/pass/` and `run/`, plus `patch/*/base.zorn` | `corpus/ir/` |
| `patch` | `<case>\n` followed by `patch/<case>/patch.zorn` | `corpus/patch/` |

The checked-in seeds are hand-written adversarial inputs: nesting at and past the 128-level
limit, a 20 000-level expression, Unicode identifiers and columns, a BOM, huge integer literals,
unterminated strings and block comments, an empty file, NUL bytes, invalid UTF-8, CR and CRLF line
ends, and malformed hash templates.

Mutations:

- bit flips
- byte set, insert and delete
- chunk duplicate, delete and swap
- truncation
- whitespace or comment insertion between tokens
- splicing from another pool entry
- dictionary insertion and word replacement (lexer keywords, contextual words, punctuation, hash
  templates, edge-case numbers, Unicode and escape snippets, nesting runs of 127 to 300 levels)
- extreme-number replacement
- short-slice repetition

A mutant is added to the pool when it produces a new signature: the stage it reached and the set
of diagnostic codes it produced. Parents are usually chosen among inputs that got past the parser.

## Running

```sh
cd compiler
cargo run --release --locked -p zorn-fuzz -- all --seconds 60      # 60 s for each target, side by side
cargo run --release --locked -p zorn-fuzz -- check --iterations 100000 --seed 7
cargo run --release --locked -p zorn-fuzz -- patch --replay target/zorn-fuzz/artifacts/patch-0123456789abcdef
```

Options:

| Option | Meaning |
|---|---|
| `--seconds N` | Mutation budget per target, after the seeds. |
| `--iterations N` | Number of mutations. Without `--seconds` or `--iterations` the default is 1000. When both are given, the run stops at whichever limit comes first. |
| `--seed S` | Decimal or `0x` hexadecimal; the default is 0. |
| `--corpus DIR` | The conformance root to seed from. |
| `--artifacts DIR` | Where offending inputs are written; the default is `compiler/target/zorn-fuzz/artifacts`. |
| `--strict` | Known issues (see below) also fail the run. |
| `--replay FILE...` | Runs each file once against a single target and reports every failing file. |

The binary prints exactly one JSON object on stdout:

```json
{"ok": true, "targets": [{"target": "syntax", "executions": 62736, "seeds": 654, "pool": 1330, "seconds": 20.332,
  "outcomes": {"parse_error": 50165, "parsed_and_formatted": 12571}, "findings": [], "known": []}, ...]}
```

`outcomes` counts executions without a finding by the furthest stage they reached. A finding has
these fields:

- `target`, `seed`
- `iteration`: the 1-based mutation number, or `null` for a seed or a replayed file
- `origin`: the seed file, the replayed file, or `mutation`
- `message`, `input_len`
- `artifact`: the path of the saved input
- `ticket`: the tracking ticket of a known issue, else `null`

`findings` lists new findings. `known` lists findings of known issues. Each list holds at most
50 findings per target, one per distinct key.

Exit status:

| Status | Meaning |
|---|---|
| 0 | No new findings. Known issues do not count unless `--strict` is given; `ok` follows the same rule. |
| 1 | New findings, or with `--strict` any finding. |
| 2 | Usage error: `{"ok": false, "error": {"code": "E_USAGE", ...}}`. |
| 3 | The corpus or a replayed file cannot be read (`E_IO`). |

## Reproducing a finding

Each offending input is written to `<artifacts>/<target>-<fnv1a-64 hex of the input>`. Replay it
with `zorn-fuzz <target> --replay <file>`.

A mutation finding also reproduces from `--seed S --iterations N`, with N at least the reported
iteration and the same corpus: each mutant depends only on the seed, the corpus and the earlier
executions.

A stack overflow aborts the process before anything is reported. While the binary runs, it writes
each input to `<artifacts>/inflight-<target>` before executing it and removes the file when it
finishes normally. A leftover `inflight-*` file is the input that crashed the process.

## Tests

`cargo test --locked -p zorn-fuzz` runs `tests/smoke.rs`. For each target it runs the complete seed
corpus plus a fixed number of mutations from a fixed seed, and fails on any new finding. The run
takes about 15 s in a debug build.

## Known issues

A known issue is a compiler bug that is already ticketed. It is listed in `KNOWN_ISSUES` in
`src/known.rs`, which the binary and the smoke test share. An entry needs all of:

- the targets and the exact finding key (the text before ` | `)
- a minimized reproducer under `corpus/known/`
- the tracking ticket

A matching finding goes into `known` with its ticket and does not fail a run, so a fuzzing gate
fails only on new findings. `--strict` turns known issues into failures as well.

`known_reproducers_replay_as_documented` in the smoke test replays each reproducer to confirm that
it still fails with its key. Remove the entry together with the fix.
