# Focus cases

`bench/docker/run.sh focus -- NAME` times one checked Zorn workload against its hand-written
ISO C17 control. A case is the trusted file `bench/steady/cases/NAME.py`. A new family adds
only that file and its own tests. The wrapper, runner and report stay unchanged. Selectors
are file names of lowercase letters, digits and `-`. `_*.py` helpers and `test_*.py` tests
are not selectors. `focus -- --list` reads each file's first docstring line without
importing it.

A case module defines three functions:

```python
"""One line for --list: what is timed, against which C file, per which unit."""

def prepare(ctx):
    # Build the real checked -O2 cell (ctx.build_cell, or ctx.zorn_build_command + ctx.cell),
    # the C control and drivers under ctx.out with ctx.cc and steady.REF_FLAGS/HOST_FLAGS.
    # Generate fixtures, and fingerprint inputs with ctx.fingerprint(path, ...).
    return {"unit": "byte", "units": 32768, "phase": "encode+decode of one block",
            "setup": {...},   # fixture, flags, work counts: anything a baseline must match
            ...}              # private entries for sample/check, never recorded

def sample(ctx, prep, side):  # side is "zorn" or "c"
    # One fresh timed run on the pinned CPU, for example ctx.run_json([...]).
    return {"ns_per_unit": 12.5, "result": "sha256:...", "result_final": ..., ...}

def check(prep, side, sample):
    # Independent oracle over the complete output (not "both sides agree"): raise
    # ValueError on any mismatch. The runner calls it on every sample of both sides.
```

The runner builds in parallel, then pins itself to one allowed CPU. It takes six pairs and
alternates which side runs first. `result` must pass `check` and be identical across sides
and rounds. So must `result_final`, the state after the timed work, when present. `units` is
the work of one sample: `timed_kernel_s` is `units × ns_per_unit` summed over all samples.
`setup` is recorded with the toolchain, image, CPU conditions, source fingerprints and built
cells. A baseline must match all of it. The C side is the C17 control only: C++ ports and
variants with checks disabled never enter the ratio.

`ctx` provides `out` (empty private directory), `cc`, `cpu`, `io_dir` (the `--io-dir` mount
or `None`), `run(argv, what)` (stdout), `run_json(argv, what)` (last stdout line as an object
without `error`), `run_all([(argv, what), ...])`, `fingerprint(*paths)`, `build_cell(source)`
and `remaining(what)`. Every command runs in its own process group under the run's
deadline. On expiry or failure the whole group is killed and the run fails without a speed
result. Use these helpers instead of `subprocess` so that this guarantee holds.

Optional `prepare_once(ctx)` does slow, untimed one-time work, such as a release build or a
large fixture. `focus --prepare -- NAME` runs it without a deadline. A timed `prepare` that
needs it must raise `steady.focus.NotPrepared` if it is missing or stale (exit 3), not rebuild it.

`_kernel.py` with `arith.py`, `arrays.py`, `calls.py`, `matrix.py` and `particles.py` is the
reference implementation.
