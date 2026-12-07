# Compiler and patch scaling

`check_scaling.py` generates four deterministic projects of exactly 500, 2,500,
10,000 and 50,000 physical agentlang source lines. The line count includes unique
source files, not project manifests or a second copy of the shared specialization
source. Projects use 4, 8, 16 or 32 named modules in an import chain, plus two
named instances of the same `Element`-specialized library. Each module has many
functions with varied arithmetic and branches; its runner calls the preceding
module and its own functions. The root cell has nested state, two payload enums,
and both specializations. The edit changes one function body in the first module.

```sh
# Choose a CPU from `taskset -pc $$`. The wrapper builds the CLI in this container.
bench/docker/run.sh test
bench/docker/run.sh --cpu 5 -- \
  python3 -IB bench/check_scaling.py --cpu 5 > compiler-scaling.json

# Short verification run: all compilers still build and execute the project.
bench/docker/run.sh --cpu 5 -- \
  python3 -IB bench/check_scaling.py --cpu 5 --sizes 500 --rounds 1 --warmup 0
```

The default is one warm-up and five measured rounds per size; `--sizes` selects
any subset and `--rounds`/`--warmup` adjust repetitions. More rounds are advisable
for tail estimates: p95 is the nearest-rank observation, not an interpolation or
an assertion about another machine. Stage operations run in fresh forked children
after their input has been prepared. Full builds and reference compilers rotate
their order each round. Temporary files, including builds, are on the wrapper's
`/tmp` tmpfs. The report contains raw samples, median and p95 wall milliseconds,
lines per second using the median, and peak RSS in KiB. Stage throughput uses the
agentlang source line count; reference throughput uses that language's own source
line count, which is reported alongside it.

| Report row | Timed work |
|---|---|
| `al-syntax` | Parse and compose the module graph from already-read member bytes. |
| `al-ir-lower` | Lower the composed syntax tree and calculate initial layouts. |
| `al-check` | Check the lowered program. |
| `al-ir-finalize` | Serialize canonical IR, calculate hashes, source and manifest. |
| `al-ir` | Sum the two IR timings from the same round; its RSS is their maximum. |
| `al-patch` | Merge and verify the parsed, single-function patch against the prepared base IR. |
| `al-codegen-c` | Generate the full C translation unit and manifest, including the generator's canonical recheck. |
| `patch-codegen` | Prepare the verified patch build and generate its C. |
| `c-backend` | Compile the generated C with the production C17, `-O2`, warning and stack-usage flags. This isolated compiler invocation excludes stack/symbol qualification. |
| `patch-check-codegen-compile` | Verify the patch, generate and build its bundle, including compiler profile detection, stack/symbol qualification and bundle writes. |
| `full-build-agentlang` | Spawn the CLI and build the complete project, including reading/composing the project, verification, C compilation and qualification. |
| `full-build-*` | Compile and link the comparable C, Rust, Go or Java project. |

The patch measurement starts with the base IR in memory and excludes patch parsing,
live-process communication and installation. The full build starts a fresh CLI
and includes project I/O. Their ratio describes these specific intervals. An
incremental *edit* does not mean cached incremental verification: the verifier
checks the complete merged program, and specialization has no cache (DESIGN.md
§§5.6, 10.6.12).

The Rust helper uses the same module-composition and compiler library APIs as the
CLI. It checks the CLI's base and edited IR hashes, the single-function derived
patch, the patch bundle's lineage and resulting hash. Every reference executable
must produce the independent numeric oracle, and the actual agentlang bundle must
execute one step and expose the expected value and nested payload state. Failed
compiles, diagnostics, missing tools and wrong results fail the run.

Each fork's `getrusage` high-water mark includes its inherited prepared input;
earlier preparation peaks do not carry into the child. `self_peak_rss_kib` and
`child_peak_rss_kib` are reported separately. The displayed peak is the larger of
the two, not the sum of simultaneous process-tree memory. Full-build rows use
Linux `wait4`, whose descendant value is likewise the largest process, not a
process-tree sum. Timing includes subprocess startup where the row invokes one.

The comparison sources have the same call graph, arithmetic, state and tagged
payload behavior. C uses concrete copies for the two specialized types; Rust and
Go use generics, Java uses boxed generics, and Go puts its multiple files in one
package. These are language-appropriate approximations, not identical type
systems, runtime checks, output artifacts or compiler pipelines. GCC and Clang
compile C17 with `-O2`, Rust uses `-O`, and Go and Java use their normal build
defaults. The Go standard library is warmed outside the samples; a changing
unused source constant forces its project package to compile in each sample.
Tool versions, input hashes, generated C size and CPU are included in the report.

The original two-binary checker audit can still be run with
`python3 -IB bench/check_scaling.py BEFORE_CLI AFTER_CLI --cpu 5`; it retains its
two historical single-file cases and output format.
