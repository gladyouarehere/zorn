#!/usr/bin/env python3
"""Attribute native AWFY kernel costs with oracle-checked, private ablation builds."""

import argparse
import hashlib
import json
import math
import os
from pathlib import Path
import re
import shlex
import statistics
import sys
import tempfile
from datetime import datetime, timezone

HERE = Path(__file__).resolve().parent
sys.path[:0] = [str(HERE), str(HERE.parent)]
import run as cross
import steady
import sweep
from audit import require_checksum
from rotation import balanced_order

COMPILERS = ("gcc", "clang")
SIZES = {
    "sieve": (5000, 50_000, 500_000, 1_000_000),
    "queens": sweep.SIZES["queens"],
    "mandelbrot": sweep.SIZES["mandelbrot"],
}
POLL = r"^ *al_safepoint\(ctx, \d+u\);\n"
STACK = r"^ *al_stack_check\(ctx, \d+u\);\n"
ENTRY = rf"({STACK})({POLL})"
EVENTS = ("cycles", "instructions", "branches", "branch_misses", "cache_misses")


def replace(text, old, new, count=1):
    if text.count(old) != count:
        raise ValueError(f"expected {count} occurrences of {old!r}")
    return text.replace(old, new)


def substitute(text, pattern, replacement, count=None):
    changed, matches = re.subn(pattern, replacement, text, flags=re.MULTILINE)
    if not matches or (count is not None and matches != count):
        raise ValueError(f"unexpected {matches} matches for {pattern!r}")
    return changed


def upstream_headers(upstream, out):
    """Specialize upstream fixed sizes while retaining bodies and data layouts."""
    out.mkdir()
    source = upstream / "benchmarks/C++/src"
    sieve = replace((source / "sieve.h").read_text(), "5000", "AWFY_SIZE", 2)
    (out / "sieve.h").write_text(replace(sieve, "669", "AWFY_EXPECTED"))
    queens = (source / "queens.h").read_text()
    for number, expression, matches in ((8, "AWFY_SIZE", 5), (16, "(2 * AWFY_SIZE)", 4),
                                        (7, "(AWFY_SIZE - 1)", 3)):
        queens = substitute(queens, rf"\b{number}\b", expression, matches)
    queens = replace(queens, "  bool place_queen(int32_t c) {",
                     "#ifdef AWFY_STUDY_NOINLINE\n  [[gnu::noinline]]\n#endif\n"
                     "  bool place_queen(int32_t c) {")
    (out / "queens.h").write_text(queens)
    return source


def build_reference(out, headers, source, name, size, expected, variant, cc="g++", extra=()):
    binary = out / f"{name}-{size}-{variant}-{cc}.so"
    cross.output(cc, *cross.CPP_FLAGS, "-I", cross.ROOT / "bench/ref", "-I", headers, "-I", source,
                 f"-DAWFY_SIZE={size}", f"-DAWFY_EXPECTED={expected}",
                 f"-DAWFY_INPUT_{name.upper()}", cross.HERE / "reference.cpp", *extra, "-o", binary)
    return "ref", binary


def rust_libraries(out, name):
    source = cross.HERE / f"{name}.rs"
    sources = {"Rust": source}
    if name == "sieve":
        # Within the fixed, verified input domain, 2 <= i <= limit and
        # 2*i <= k <= limit whenever the respective accesses execute.
        text = replace(source.read_text(), "flags[(i - 1) as usize]", "unsafe { *flags.get_unchecked((i - 1) as usize) }")
        text = replace(text, "flags[(k - 1) as usize] = false;",
                       "unsafe { *flags.get_unchecked_mut((k - 1) as usize) = false; }")
        private = out / "sieve_no_bounds.rs"
        private.write_text(text)
        sources["Rust/no_bounds"] = private
    libraries = {}
    for label, src in sources.items():
        library = out / f"lib{src.stem}.a"
        cross.output("rustc", *cross.RUST_FLAGS, src, "-o", library)
        libraries[label] = library
    return libraries


def queens_inlining(text, helper, qualifier):
    return substitute(text, rf"^(static )((?:bool|void) al_fn_{helper}\()", rf"\g<1>{qualifier} \g<2>", 2)


def direct_unsigned_sub(text):
    return replace(text, "    AL_PRIVATE_DEF_CHECK_BIN(TAG, T, sub, -, a < b) \\\n",
                   "    AL_PRIVATE_INLINE T al_sub_##TAG(al_ctx_t *ctx, T a, T b, uint32_t site) { \\\n"
                   "        if (a < b) al_trap(ctx, AL_TRAP_INT_OVERFLOW, site); \\\n"
                   "        return (T)(a - b); \\\n"
                   "    } \\\n")


def variants(name):
    checks = {
        "no_overflow": {"overflow"},
        "no_safepoints": {"safepoints"},
        "no_loop_polls": {"loop_polls"},
        "no_stack": {"stack"},
    }
    if name != "mandelbrot":
        checks["no_bounds"] = {"bounds"}
    if name == "queens":
        checks.update({"no_getter_entry": {"getter_entry"}, "no_repeat_polls": {"repeat_polls"},
                       "inline_setter": set(), "outline_getter": set()})
    if name == "mandelbrot":
        checks["direct_unsigned_sub"] = set()
    checks["no_measured_checks"] = {"overflow", "safepoints", "stack"}
    if name != "mandelbrot":
        checks["no_measured_checks"].add("bounds")
    return checks


def patch(text, variant, removes):
    if "safepoints" in removes:
        text = substitute(text, POLL, "")
    if "loop_polls" in removes:
        # Entry polls immediately follow their stack check. Queens also has
        # four consecutive repeat-initializer polls (removed separately).
        entries = len(re.findall(STACK, text, flags=re.MULTILINE))
        text = substitute(text, ENTRY, r"\g<1>/* entry poll */ \g<2>", entries)
        if "al_fn_solve(" in text:
            text = protect_repeat_polls(text)
        text = substitute(text, POLL, "").replace("/* entry poll */ ", "").replace("/* repeat poll */ ", "")
    if "stack" in removes:
        text = substitute(text, STACK, "")
    if "getter_entry" in removes:
        text = substitute(text, r"(^static bool al_fn_get_row_column[^;\n]+\n\{\n)" + ENTRY,
                          r"\g<1>", 1)
    if "repeat_polls" in removes:
        text = substitute(protect_repeat_polls(text), r"^/\* repeat poll \*/ [^\n]+\n", "", 4)
    if variant == "inline_setter":
        text = queens_inlining(text, "set_row_column", "inline __attribute__((always_inline))")
    if variant == "outline_getter":
        text = queens_inlining(text, "get_row_column", "__attribute__((noinline))")
    return text


def protect_repeat_polls(text):
    # Match the four small array fills in solve(), independently of site IDs.
    pattern = (r"^(    al_safepoint\(ctx, \d+u\);\n)(?=    for \(;;\) \{\n"
               r"        if \(!\(\w+ < (?:12|24)u\)\) break;\n"
               r"        v_board\.f_(?:free_rows|free_maxs|free_mins|queen_rows)\.e\[)")
    return substitute(text, pattern, r"/* repeat poll */ \g<1>", 4)


def save_artifact(archive, label, binary, generated=None, flags=None):
    (archive / f"{label}.asm").write_text(cross.output("objdump", "-d", "-w", "-Mintel", binary))
    if generated:
        (archive / f"{label}.c").write_bytes(generated.read_bytes())
    if generated and flags:
        cc_flags = [f for f in flags if f not in {"-shared", "-fstack-usage"}]
        cross.output("clang", *cc_flags, "-S", "-emit-llvm", generated, "-o", archive / f"{label}.ll")


def build_cells(out, cli, name, archive):
    cells, manifests = {}, {}
    source = cross.HERE / f"{name}.al"
    if name == "mandelbrot":
        early_exit = out / "mandelbrot-early-exit.al"
        text = replace(source.read_text(), "            let mut not_done = true;\n", "")
        text = replace(text, "while not_done && z < 50", "while z < 50")
        text = replace(text, "                if zrzr + zizi > 4.0 {\n"
                       "                    not_done = false;\n"
                       "                    escape = 1;\n"
                       "                }\n"
                       "                z += 1;",
                       "                z += 1;\n"
                       "                if zrzr + zizi > 4.0 {\n"
                       "                    escape = 1;\n"
                       "                    break;\n"
                       "                }")
        early_exit.write_text(text)
    for cc in COMPILERS:
        bundle = out / f"{name}-{cc}.albundle"
        env = {**os.environ, "CC": cc}
        cross.output(cli, "--json", "build", source, "-o", bundle, env=env)
        manifest = json.loads((bundle / "manifest.json").read_text())
        flags = shlex.split(manifest["build"]["flags"])
        manifests[cc] = {key: manifest[key] for key in ("ir_hash", "bundle_hash", "build")}
        baseline = bundle / manifest["binary"]
        cells[f"agentlang/{cc}"] = "step", baseline
        generated = bundle / "generated.c"
        save_artifact(archive, f"{name}-{cc}", baseline, generated, flags if cc == "clang" else None)
        for variant, removes in variants(name).items():
            private = out / f"{name}-{cc}-{variant}"
            private.mkdir()
            src = private / "generated.c"
            src.write_text(patch(generated.read_text(), variant, removes))
            header = steady.patch_header((bundle / "agentlang_rt.h").read_text(), removes, variant)
            if variant == "direct_unsigned_sub":
                header = direct_unsigned_sub(header)
            (private / "agentlang_rt.h").write_text(header)
            binary = private / "variant.so"
            cross.output(cc, *flags, src, "-o", binary)
            cells[f"agentlang/{cc}/{variant}"] = "step", binary
            save_artifact(archive, private.name, binary, src, flags if cc == "clang" else None)
        if name == "mandelbrot":
            candidate = out / f"{name}-{cc}-early_exit.albundle"
            cross.output(cli, "--json", "build", early_exit, "-o", candidate, env=env)
            metadata = json.loads((candidate / "manifest.json").read_text())
            binary = candidate / metadata["binary"]
            cells[f"agentlang/{cc}/early_exit"] = "step", binary
            save_artifact(archive, candidate.stem, binary, candidate / "generated.c", flags if cc == "clang" else None)
    return cells, manifests


def hardware_pmu(cpu):
    """Use the PMU for the pinned core on hybrid hosts, where generic events can open idle."""
    for path in sorted(Path("/sys/bus/event_source/devices").glob("cpu_*")):
        try:
            cpus = (path / "cpus").read_text().strip().split(",")
            pmu_type = int((path / "type").read_text())
        except OSError:
            continue
        for item in cpus:
            bounds = [int(bound) for bound in item.split("-")]
            if bounds[0] <= cpu <= bounds[-1]:
                return {"device": path.name, "type": pmu_type}
    return {"device": "generic", "type": None}


def run_case(host, binaries, case, cycles, pmu):
    labels = list(binaries)
    # Keep both orientations of the rotation, even in a short run.
    rounds = cycles * 2 * len(labels)
    pmu_flags = ["--pmu-type", str(pmu["type"])] if pmu["type"] is not None else []
    commands = {label: [host, mode, binary, "--steps", str(case.native_steps), "--samples", "1",
                        "--warmup", str(case.native_warmup), "--validate", "1", "--size", str(case.size),
                        "--counters", *pmu_flags] for label, (mode, binary) in binaries.items()}
    observations = []
    timings = {label: [] for label in labels}
    for round_number in range(rounds):
        row = []
        for label in balanced_order(labels, round_number):
            sample = json.loads(cross.output(*commands[label]))
            require_checksum(sample, case.expected)
            ns, = sample.pop("ns_per_step")
            if not math.isfinite(ns) or ns <= 0:
                raise ValueError(f"{label}: invalid timing {ns}")
            timings[label].append(ns)
            counts, = sample["hardware_counters"]
            row.append([label, ns, sample["result"], sample["result_final"],
                        [[counts[e][field] for field in ("value", "enabled_ns", "running_ns")]
                         if counts[e] is not None else None for e in EVENTS],
                        [sample["counter_open_errno"][e] for e in EVENTS]])
        observations.append(row)
    return {
        "size": case.size, "expected": case.expected, "work_units": case.work_units,
        "steps": case.native_steps, "warmup": case.native_warmup,
        "median_ns": {label: statistics.median(values) for label, values in timings.items()},
        "rounds": observations,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cycles", type=int, default=1, help="complete forward/reverse rotations per input")
    parser.add_argument("--workload", choices=SIZES, action="append")
    parser.add_argument("--output", type=Path, required=True, help="raw JSON output file")
    parser.add_argument("--artifacts", type=Path, required=True, help="directory for disassembly and LLVM IR")
    args = parser.parse_args()
    if args.cycles < 1:
        parser.error("--cycles must be positive")
    cpu = steady.pick_cpu()
    os.sched_setaffinity(0, {cpu})
    upstream = Path(os.environ["AWFY_CHECKOUT"])
    head = cross.output("git", "-C", upstream, "rev-parse", "HEAD")
    if head != cross.UPSTREAM or cross.output("git", "-C", upstream, "status", "--porcelain", "--", "benchmarks/C++/src"):
        parser.error("expected clean pinned AWFY C++ sources")
    cli = steady.find_agentlang(None)
    pmu = hardware_pmu(cpu)
    args.artifacts.mkdir(parents=True, exist_ok=True)
    report = {
        "schema": 1, "started_utc": datetime.now(timezone.utc).isoformat(),
        "revision": cross.output("git", "-C", cross.ROOT, "rev-parse", "HEAD"),
        "harness_sha256": hashlib.sha256((cross.ROOT / "bench/harness/bench_host.c").read_bytes()).hexdigest(),
        "upstream": head, "conditions": cross.conditions(cpu), "data_caches": sweep.data_caches(cpu),
        "toolchains": {tool: cross.output(tool, "--version").splitlines()[0]
                       for tool in (*COMPILERS, "g++", "clang++", "rustc")},
        "sample_columns": ["implementation", "ns_per_step", "result", "result_final",
                           "hardware_counters", "counter_open_errno"],
        "pmu": {**pmu, "events": EVENTS, "counter_columns": ["value", "enabled_ns", "running_ns"]},
        "workloads": {},
    }
    with tempfile.TemporaryDirectory(prefix="kernel-attribution-") as temp:
        out = Path(temp)
        host = cross.build_host(out)
        headers = out / "upstream"
        source = upstream_headers(upstream, headers)
        for name in args.workload or SIZES:
            cells, manifests = build_cells(out, cli, name, args.artifacts)
            rust = rust_libraries(out, name)
            default_size, expected, base_steps, base_warmup, *_ = cross.CASES[name]
            checksum, base_work = sweep.ORACLES[name](default_size)
            if checksum != expected:
                raise ValueError(f"{name}: independent oracle disagrees with AWFY")
            points = []
            for size in SIZES[name]:
                checksum, work = sweep.ORACLES[name](size)
                steps = max(1, round(base_steps * base_work / work))
                warmup = max(1, round(base_warmup * base_work / work))
                case = cross.Case(size, checksum, steps, warmup, 0, 0, 0, 0, work)
                builds = {
                    "C++/upstream": ("upstream", "g++", [f"-DAWFY_{name.upper()}"]),
                    "C++/matched": ("matched", "g++", [f"-DAWFY_MATCHED_{name.upper()}"]),
                    "C++/matched-clang": ("matched", "clang++", [f"-DAWFY_MATCHED_{name.upper()}"]),
                    **{label: (library.stem, "g++", ["-DAWFY_KERNEL", library]) for label, library in rust.items()},
                }
                if name == "queens":
                    builds["C++/upstream-noinline"] = ("upstream-noinline", "g++",
                                                      ["-DAWFY_QUEENS", "-DAWFY_STUDY_NOINLINE"])
                binaries = {}
                for label, (variant, cc, extra) in builds.items():
                    binaries[label] = build_reference(out, headers, source, name, size, checksum, variant, cc, extra)
                    if size == default_size:
                        binary = binaries[label][1]
                        save_artifact(args.artifacts, binary.stem, binary)
                print(f"{name} size {size}: {len(cells) + len(binaries)} builds", file=sys.stderr, flush=True)
                points.append(run_case(host, {**binaries, **cells}, case, args.cycles, pmu))
                report["workloads"][name] = {"agentlang_builds": manifests, "points": points}
                pending = args.output.with_name(f".{args.output.name}.{os.getpid()}.tmp")
                with pending.open("w") as stream:
                    json.dump(report, stream, separators=(",", ":"))
                    stream.write("\n")
                pending.replace(args.output)


if __name__ == "__main__":
    main()
