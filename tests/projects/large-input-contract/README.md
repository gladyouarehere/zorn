# Large local input contract (A94)

Run the generated checkout and live-edit scenario with Python 3, a built CLI
and host, and a working native toolchain.

```sh
make all
python3 -B tests/projects/large-input-contract/checkout.py compiler/target/debug/agentlang
```

The scenario also runs as part of the `project_cli` Cargo test. Use
`-- --nocapture` to see its JSON measurements. It runs `check`, `pack`, `ir`,
`build`, and `run` on a generated checkout with 325 source members and 66
libraries, verifies IR against independently flattened source, and exercises
`diff`, `prepare`, and a live `apply` against the exact base. The report
includes byte counts for source, manifests, and an unlisted asset, along with
the checked declaration count and peak child RSS in KiB across the scenario.
The host runs paused, so the test can check state before and after the edit.

Set `AGENTLANG_PROJECT_INPUT_BYTES` to a nonnegative decimal byte count to
bound checkout manifests and source members read by one CLI invocation.
Unset it for unrestricted checkout reads. The cap includes JSON whitespace
and transitive library inputs, including listed libraries that the source
doesn't import. The two project operands of `diff` and `prepare` share the
same cap. The quota scenario checks that a refusal leaves an existing
bundle intact.

Run the reference checks with Python 3 and the standard library.

```sh
python3 tests/projects/large-input-contract/check.py
```

The checker generates all vectors in a temporary directory. The positive vectors
split the same small word-counting program into two ordered declarations. The
checker measures the input files, records their exact bytes by SHA-256, moves the
checkout, then verifies each recorded manifest, ordered member list and library
edge from the input image. The reference image represents the input part of a
package. CLI and bundle verification use the candidate mode below.

| Passing vector | Boundary exercised |
|---|---|
| `manifest-bytes` | 65,537 UTF-8 bytes in one project manifest, using valid trailing JSON whitespace |
| `member-count` | 257 explicitly listed members, including 255 empty fragments |
| `aggregate-source` | Over 8 MiB of member bytes across the application and its listed library graph. Two 4 MiB members include one in an unimported transitive library. Each individual project is below 8 MiB. |
| `direct-libraries` | 65 distinct paths in a single `libraries` list |
| `transitive-libraries` | 65 unique library projects with at most two edges in any list. One library is reached directly and through another library. |
| `version-requirements` | 65 distinct satisfied version requirements, including transitive names |
| `package-descriptor` | 2,097,153 bytes in valid `package.json`, using trailing JSON whitespace |

The constrained vector reuses `aggregate-source` with a test-only operator quota
of 6,291,456 actual input bytes. Reading one byte past the budget detects the
failure in the transitive member. The CLI contract is exit 3 and
`E_INPUT_RESOURCE` with the following details, where the path is shown relative
to the checkout.

```json
{
  "path": "libs/lib01.al",
  "reason": "quota",
  "kind": "input_bytes",
  "limit": 6291456,
  "observed": 6291457,
  "index": 0
}
```

The reference check exercises both an absent output and an existing destination.
It checks the directory entries and the bytes of the previous artifact after the
failure. The fixture supplies the quota directly to the reference reader.

To check a CLI implementing A94, supply its binary with a working native build
toolchain available.

```sh
python3 tests/projects/large-input-contract/check.py --candidate /path/to/agentlang
```

Candidate mode runs `check`, `pack`, `package` and an offline `build` for every
passing vector. It compares packed source and IR hash to a one-member baseline.
It verifies recorded inputs, hash equality on rebuild, and byte equality of
`source.al`, `ir.json` and `generated.c`. The constrained check uses the reference
reader in both modes because A94 leaves the operator quota interface to the
implementation. The vectors exercise the local disk interface covered by
[DESIGN.md](../../../DESIGN.md#101-v03-reproducible-multi-file-programs).
