#!/usr/bin/env python3
"""Audit the measured cross-language benchmark artifacts and sample batches."""
import argparse
from dataclasses import dataclass
import hashlib
from itertools import permutations
import json
import math
import os
from pathlib import Path
import re
import shutil
import statistics
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import go_bench
import run as kernels
import storage_bench as storage


# Alternate inputs exercise different work and yield different checksums.
ALTERNATE = {"sieve": 997, "queens": 2, "mandelbrot": 30, "storage": 6, "permute": 5}
MIN_BATCH_NS = 5_000_000
MAX_COLD_RATIO = 1.25
TIMEOUT = 120
TRAP_SITE_BYTES = 24  # Two pointers and two u32 fields under the x86-64 ABI.


def oracle(workload, size):
    if workload == "sieve":
        return sum(all(n % d for d in range(2, math.isqrt(n) + 1)) for n in range(2, size + 1))
    if workload == "queens":
        for columns in permutations(range(size)):
            if (len({row + col for row, col in enumerate(columns)}) == size
                    and len({row - col for row, col in enumerate(columns)}) == size):
                return 1
        return 0
    if workload == "storage":
        return (4 ** size - 1) // 3
    if workload == "permute":
        # One call for size 0; otherwise one call plus size + 1 calls one size smaller.
        calls = 1
        for n in range(1, size + 1):
            calls = 1 + (n + 1) * calls
        return calls
    # Compute individual escape bits using complex iteration, then pack each row.
    total = 0
    for y in range(size):
        row = 0
        for x in range(size):
            c = complex(2.0 * x / size - 1.5, 2.0 * y / size - 1.0)
            z = 0j
            escaped = False
            for _ in range(50):
                real = z.real * z.real - z.imag * z.imag + c.real
                # AWFY computes the imaginary component with the new real component.
                z = complex(real, 2.0 * real * z.imag + c.imag)
                if z.real * z.real + z.imag * z.imag > 4.0:
                    escaped = True
                    break
            row = (row << 1) | escaped
        row <<= (-size) % 8
        total += sum(row.to_bytes((size + 7) // 8, "big"))
    return total


def capture(*command, **kwargs):
    result = subprocess.run(command, capture_output=True, text=True, timeout=TIMEOUT, **kwargs)
    if result.returncode:
        message = (result.stderr or result.stdout).strip()
        raise ValueError(f"exit {result.returncode} from {Path(command[0]).name}: {message[-2000:]}")
    return result.stdout


def sample(command, java=False):
    stdout = capture(*command)
    if java:
        first, rest = stdout.splitlines()
        return json.loads(first) | json.loads(rest)
    measurement = json.loads(stdout)
    if not isinstance(measurement, dict):
        raise ValueError("benchmark must emit a JSON object")
    return measurement


def option(command, flag, value):
    command[command.index(flag) + 1] = str(value)


def probe_command(command, label, size, expected):
    command = list(command)
    if label.startswith("Java "):
        command[-4:] = [str(size), str(expected), "1", "1"]
    elif label == "Go":
        command[-5:] = [str(size), str(expected), "0", "1", "1"]
    elif is_shared_library(command):
        option(command, "--steps", 1)
        option(command, "--samples", 1)
        option(command, "--warmup", 0)
        if "--size" in command:
            option(command, "--size", size)
        else:
            command.extend(("--size", str(size)))
    else:
        # Python kernel adapters accept a size. Probe a trailing depth for
        # Storage adapters, which currently take warmup and sample counts.
        command.append(str(size))
    return command


def is_shared_library(command):
    return len(command) > 2 and Path(command[2]).suffix == ".so"


def require_checksum(measurement, expected):
    values = [measurement.get(key) for key in ("result", "result_final")]
    if any(type(value) is not int or value != expected for value in values):
        raise ValueError(f"expected checksum {expected} before and after timing, got {values}")


def runtime_check(command, label, size, expected, alternate, alternate_expected, directory=None):
    probes = []
    for requested, checksum in ((size, expected), (alternate, alternate_expected)):
        probe = {"size": requested, "expected": checksum}
        try:
            args = probe_command(command, label, requested, checksum)
            if label == "Go":
                measured = go_bench.sample(args, directory / "storage_rss")
            else:
                measured = sample(args, label.startswith("Java "))
            values = [measured.get(key) for key in ("result", "result_final")]
            probe["actual"] = [value if type(value) is int else None for value in values]
            require_checksum(measured, checksum)
        except AUDIT_ERRORS as error:
            probe["error"] = str(error)
        probes.append(probe)
    ok = expected != alternate_expected and all("error" not in probe for probe in probes)
    return verdict(ok, probes=probes)


def verdict(ok, **details):
    return {"status": "pass" if ok else "fail", **details}


def not_applicable(reason):
    return {"status": "not_applicable", "reason": reason}


@dataclass(frozen=True)
class Instruction:
    address: int
    length: int
    function: str
    opcode: str
    operands: str


def instructions(disassembly):
    function = ""
    for line in disassembly.splitlines():
        label = re.match(r"^[0-9a-f]+ <(.+)>:$", line)
        if label:
            function = label[1]
        insn = re.match(r"^\s*([0-9a-f]+):\s+((?:[0-9a-f]{2} )+)\s*([a-z][a-z0-9.]*)\s*(.*)$", line)
        if insn:
            yield Instruction(int(insn[1], 16), len(insn[2].split()), function, insn[3], insn[4])


def nm_symbols(path, *options):
    result = {}
    for line in capture("nm", "--defined-only", "--format=posix", *options, path).splitlines():
        match = re.fullmatch(r"(.+) (\S) ([0-9a-f]+)(?: ([0-9a-f]+))?\s*", line)
        if not match:
            raise ValueError(f"unrecognized nm symbol: {line}")
        name, _, address, size = match.groups()
        result[name.split("@", 1)[0]] = (int(address, 16), int(size or "0", 16))
    return result


def linkage_check(path, code, internal, expected_exports):
    exports = set(nm_symbols(path, "--dynamic"))
    unexpected = sorted(exports - expected_exports)
    missing = sorted(expected_exports - exports)
    calls = set()
    for insn in code:
        if insn.opcode.startswith(("call", "jmp")):
            target = re.search(r"<([^<>@]+)@plt(?:[+-][^<>]*)?>", insn.operands)
            if target and target[1] in internal:
                calls.add((insn.function, target[1]))
    return verdict(not (unexpected or missing or calls),
                   export_count=len(exports), unexpected_export_count=len(unexpected),
                   unexpected_export_examples=unexpected[:12], missing_exports=missing,
                   internal_plt_call_count=len(calls),
                   internal_plt_call_examples=[{"caller": caller, "target": target}
                                               for caller, target in sorted(calls)[:12]])


# Generated source has a site table even for checks the optimizer can prove
# redundant. Count source sites separately from the native code replay.
CHECK_HELPERS = {
    "checked_entry": r"al_stack_check",
    "safepoints": r"al_safepoint",
    "overflow": r"al_(?:add|sub|mul|div|rem|neg)_[iu]\w*",
    "bounds": r"al_(?:index|seq_at|arena_at)",
}
CELL_HOOKS = {"al_g_init", "al_g_step", "al_g_check_invariants"}
GENERATED_BODY = re.compile(
    r"^static [^\n]*\b(al_(?:fn_\w+|fm_\w+|ce_\w+|g_\w+))\(al_ctx_t \*ctx[^\n]*\)\n\{\n(.*?)^\}",
    re.M | re.S,
)
REQUIRED_CHECKS = {
    "sieve": set(CHECK_HELPERS),
    "queens": set(CHECK_HELPERS),
    "mandelbrot": set(CHECK_HELPERS) - {"bounds"},
    "storage": set(CHECK_HELPERS),
    "permute": set(CHECK_HELPERS),
}


def safety_check(workload, label, path, symbols, directory):
    bundle = path.parent
    manifest = json.loads((bundle / "manifest.json").read_text())
    source = (bundle / "generated.c").read_bytes()
    source_text = source.decode()
    header = (bundle / "agentlang_rt.h").read_bytes()
    if header != (kernels.ROOT / "runtime/include/agentlang_rt.h").read_bytes():
        raise ValueError("bundled runtime header differs from the checked repository header")
    if manifest["bundle_hash"] != hashlib.sha256(source).hexdigest():
        raise ValueError("generated.c digest differs from the bundle manifest")
    table = re.search(r"static const al_trap_site_t al_g_sites\[\] = \{\n(.*?)\n\};",
                      source_text, re.S)
    count = manifest["trap_site_count"]
    if (not table or len(table[1].splitlines()) != count
            or f".trap_site_count = {count}u," not in source_text
            or symbols.get("al_g_sites", (0, 0))[1] != count * TRAP_SITE_BYTES):
        raise ValueError("generated, manifest and native trap-site counts disagree")
    sites = {}
    for kind, helper in CHECK_HELPERS.items():
        matches = re.findall(rf"\b{helper}\(ctx, [^\n]*?\b(\d+)u\)", source_text)
        sites[kind] = sorted({int(site) for site in matches})
    entries = sites["checked_entry"]
    polls = sites["safepoints"]
    if (not set(entries) < set(polls) or any(site >= count for values in sites.values() for site in values)
            or any(not sites[kind] for kind in REQUIRED_CHECKS[workload])):
        raise ValueError(f"required generated check sites are missing or invalid: {sites}")
    functions = {name: body for name, body in GENERATED_BODY.findall(source_text)
                 if name in CELL_HOOKS or name.startswith(("al_fn_", "al_fm_", "al_ce_"))}
    if not CELL_HOOKS <= functions.keys() or not CELL_HOOKS <= symbols.keys():
        raise ValueError("checked cell hooks are missing from the source or native symbol table")
    for name, body in functions.items():
        if not re.search(r"^\s*al_stack_check\(ctx, (\d+)u\);\n"
                         r"\s*al_safepoint\(ctx, \1u\);", body, re.M):
            raise ValueError(f"{name} has no matching stack check and entry poll")

    # Recompile against the trusted header and shipping flags. Compare the exact
    # code and data, including inlined checks, cold blocks and descriptor metadata.
    # This avoids equating a source-site count with an optimizer-dependent count
    # of branches or callbacks.
    cc = "clang" if label.endswith("(clang)") else "gcc"
    flags = [*kernels.steady.SHIPPED_FLAGS, "-fstack-usage"]
    if manifest["build"]["flags"].split() != flags or not manifest["build"]["cc"].startswith(cc + " "):
        raise ValueError(f"unexpected cell build configuration: {manifest['build']}")
    directory.mkdir()
    (directory / "generated.c").write_bytes(source)
    (directory / "agentlang_rt.h").write_bytes(header)
    capture(cc, *flags, "-I.", "generated.c", "-o", "generated.so", cwd=directory)
    rebuilt = directory / "generated.so"
    matches_rebuild = path.read_bytes() == rebuilt.read_bytes()
    return verdict(matches_rebuild, source_sites=sites, checked_functions=sorted(functions),
                   trap_site_count=count, trap_table_bytes=symbols["al_g_sites"][1],
                   matches_checked_rebuild=matches_rebuild)


def text_section(path):
    match = re.search(r"^\s*\d+\s+\.text\s+([0-9a-f]+)\s+([0-9a-f]+)\s+[0-9a-f]+\s+([0-9a-f]+)",
                      capture("objdump", "-h", path), re.M)
    if not match:
        raise ValueError("no native .text section")
    return tuple(int(field, 16) for field in match.groups())


def output_stores(workload, code):
    for insn in code:
        if insn.opcode != "mov":
            continue
        target, _, value = insn.operands.partition(",")
        if workload == "queens":
            # Row-indexed column stores in the recursive placement. Board
            # layout and register allocation vary across native compilers.
            if (re.search(r"place_?queen", insn.function, re.I)
                    and re.fullmatch(r"DWORD PTR \[.*\*4(?:[+-]0x[0-9a-f]+)?\]", target)
                    and re.fullmatch(r"e[a-z]{2}|r\d+d", value.strip())):
                yield insn
        elif workload == "permute":
            # 32-bit register stores in the ports' recursion and swap functions:
            # element swaps and, for some compilers, the call count.
            if (re.search(r"permute_?prefix|swap_?elements|matched_(?:permute|swap)", insn.function, re.I)
                    and re.fullmatch(r"DWORD PTR \[.*\]", target)
                    and re.fullmatch(r"e[a-z]{2}|r\d+d", value.strip())):
                yield insn
        elif (re.search(r"step|sieve|kernel", insn.function, re.I)
              and target.startswith("BYTE PTR [") and value.strip() == "0x0"):
            yield insn


def native_output_check(workload, path, code, command, label, size, expected, directory):
    stores = list(output_stores(workload, code))
    if not stores:
        return verdict(False, reason="no output stores found in the kernel disassembly")
    # Suppress the identified stores on a disposable copy. The unmodified
    # artifact must pass, and the control must complete with a wrong checksum.
    # A crash is insufficient evidence that the checksum observes the output.
    length, address, offset = text_section(path)
    contents = bytearray(path.read_bytes())
    for store in stores:
        relative = store.address - address
        if not (0 <= relative and relative + store.length <= length):
            raise ValueError("store is outside the native .text section")
        start = offset + relative
        contents[start:start + store.length] = b"\x90" * store.length
    probe = probe_command(command, label, size, expected)
    require_checksum(sample(probe), expected)
    with tempfile.TemporaryDirectory(prefix="without-output-stores-", dir=directory) as tmp:
        copy = Path(tmp) / path.name
        copy.write_bytes(contents)
        probe[2] = copy
        control = sample(probe)
    observed = [control.get(key) for key in ("result", "result_final")]
    return verdict(all(type(value) is int and value != expected for value in observed),
                   store_count=len(stores), expected_checksum=expected, control_checksums=observed)


def permute_output_check(path, code, command, label, size, expected, directory):
    # Every swap is undone after its recursive call, so suppressing all swap
    # stores leaves both the count and the final array unchanged. Suppress one
    # store at a time instead. A one-element run swaps an element only with
    # itself, so its count survives a lost swap store but not a lost count
    # store. The final-array check observes a swap store when suppressing it
    # keeps that run correct and makes the full run report 0, the unrestored
    # value.
    stores = list(output_stores("permute", code))
    if not stores:
        return verdict(False, reason="no output stores found in the kernel disassembly")
    length, address, offset = text_section(path)
    original = path.read_bytes()
    single_expected = oracle("permute", 1)
    full = probe_command(command, label, size, expected)
    single = probe_command(command, label, 1, single_expected)
    require_checksum(sample(full), expected)
    require_checksum(sample(single), single_expected)
    controls = []
    with tempfile.TemporaryDirectory(prefix="without-one-store-", dir=directory) as tmp:
        copy = Path(tmp) / path.name
        full[2] = single[2] = copy
        for store in stores:
            relative = store.address - address
            if not (0 <= relative and relative + store.length <= length):
                raise ValueError("store is outside the native .text section")
            contents = bytearray(original)
            contents[offset + relative:offset + relative + store.length] = b"\x90" * store.length
            copy.write_bytes(contents)
            control = {"address": hex(store.address)}
            try:
                control["single_checksums"] = [sample(single).get(key) for key in ("result", "result_final")]
                control["checksums"] = [sample(full).get(key) for key in ("result", "result_final")]
            except AUDIT_ERRORS as error:
                control["error"] = str(error)[-200:]
            controls.append(control)
            if (control.get("single_checksums") == [single_expected] * 2
                    and control.get("checksums") == [0, 0]):
                return verdict(True, store_count=len(stores), expected_checksum=expected,
                               observed_store=control, controls_run=len(controls))
    return verdict(False, reason="no single suppressed store made the final-array check report 0",
                   store_count=len(stores), control_examples=controls[:12])


def output_check(workload, command, label, path, code, size, expected, directory):
    if workload == "mandelbrot":
        return not_applicable("the kernel output is a scalar checksum")
    if workload == "storage":
        return verdict(False, reason="the reported node count does not observe stored child/leaf contents")
    if workload == "permute" and (label.endswith("(upstream)") or label == "Python"):
        return verdict(False, reason="upstream Permute returns its call count without reading its array")
    if path and workload == "permute":
        return permute_output_check(path, code, command, label, size, expected, directory)
    if path:
        return native_output_check(workload, path, code, command, label, size, expected, directory)
    if label == "Go":
        return not_applicable("output-store controls require a shared library or JVM bytecode")
    if label.startswith("Java "):
        classes = command[command.index("-cp") + 1]
        if workload == "queens" and label == "Java (upstream)":
            return verdict(False, reason="upstream Queens returns success without reading the stored board")
        klass, store, load = {"sieve": ("Sieve", "bastore", "baload"),
                              "permute": ("CrossLanguageJava$Permuter", "iastore", "iaload")}.get(
            workload, ("CrossLanguageJava$Board", "iastore", "iaload"))
        bytecode = capture("javap", "-c", "-p", "-classpath", classes, klass)
        counts = {op: len(re.findall(rf"^\s*\d+:\s+{op}\b", bytecode, re.M)) for op in (store, load)}
        return verdict(all(counts.values()), bytecode=counts)
    if workload == "queens":
        return verdict(False, reason="upstream Queens returns success without reading the stored board")
    return not_applicable("the Python Sieve implementation has no native benchmark artifact")


def timing_check(batches, rounds):
    invalid = [i for i, duration in enumerate(batches)
               if not math.isfinite(duration) or duration <= 0]
    if len(batches) != rounds or rounds < 3 or invalid:
        return verdict(False, reason="incomplete or invalid timing batches",
                       expected_rounds=rounds, recorded_rounds=len(batches), invalid_rounds=invalid)
    median = statistics.median(batches[1:])
    short = [i for i, duration in enumerate(batches) if duration < MIN_BATCH_NS]
    ratio = batches[0] / median
    return verdict(not short and ratio <= MAX_COLD_RATIO, batch_ns=batches,
                   short_rounds=short, subsequent_median_ns=median, round_0_ratio=ratio,
                   cold_spike=ratio > MAX_COLD_RATIO)


def batch_ns(command, label, workload, measurement):
    if label.startswith("Java "):
        times = measurement["steady_ns"]
        count = int(command[-1])
        steps = 1
    else:
        times = measurement["ns_per_step"]
        if is_shared_library(command):
            count = int(command[command.index("--samples") + 1])
            steps = int(command[command.index("--steps") + 1])
        elif label == "Go":
            steps, count = map(int, command[-2:])
        elif workload == "storage":
            count = int(command[-1])
            steps = 1
        else:
            count = 1
            steps = kernels.CASES[workload][4]
    if len(times) != count or any(not math.isfinite(value) or value <= 0 for value in times):
        raise ValueError(f"expected {count} positive, finite timings")
    return sum(times) * steps


AUDIT_ERRORS = (OSError, ValueError, RuntimeError, subprocess.SubprocessError, KeyError, TypeError)


def checked(function, *args):
    try:
        return function(*args)
    except AUDIT_ERRORS as error:
        return verdict(False, reason=str(error))


def implementations(workload, commands, directory, rounds):
    size, declared = (7, storage.EXPECTED) if workload == "storage" else kernels.CASES[workload][:2]
    expected = oracle(workload, size)
    if expected != declared:
        raise ValueError(f"{workload}: runner expects {declared}, independent oracle gives {expected}")
    alternate = ALTERNATE[workload]
    alternate_expected = oracle(workload, alternate)
    results = {}
    timings = {label: [] for label in commands}
    errors = {label: [] for label in commands}
    labels = list(commands)
    if rounds is None:
        rounds = 2 * len(labels)
    before = kernels.conditions(min(os.sched_getaffinity(0)))
    for i in range(rounds):
        for label in kernels.rotation(labels, i):
            command = commands[label]
            try:
                if label == "Go":
                    measured = go_bench.sample(command, directory / "storage_rss")
                elif workload == "storage":
                    measured = sample([directory / "storage_rss", *command], label.startswith("Java "))
                else:
                    measured = sample(command, label.startswith("Java "))
                require_checksum(measured, expected)
                timings[label].append(batch_ns(command, label, workload, measured))
            except AUDIT_ERRORS as error:
                errors[label].append({"round": i, "reason": str(error)})
    after = kernels.conditions(min(os.sched_getaffinity(0)))

    for label, command in commands.items():
        cell = label.startswith("agentlang ")
        result = results[label] = {
            "runtime_parameterization": runtime_check(command, label, size, expected,
                                                      alternate, alternate_expected, directory),
            "timing": timing_check(timings[label], rounds),
        }
        if errors[label]:
            result["timing"]["errors"] = errors[label]

        shared = is_shared_library(command)
        path, code = None, []
        if shared:
            path = Path(command[2])
            exports = {"al_cell_describe"} if cell else {"bench_ref_describe", "bench_ref_set_size"}
            try:
                if "x86-64" not in capture("objdump", "-f", path):
                    raise ValueError("the auditor supports x86-64 ELF shared libraries")
                code = list(instructions(capture("objdump", "-d", "-w", "-Mintel", path)))
                if not code:
                    raise ValueError("no native instructions found")
                symbols = nm_symbols(path)
                result["linkage"] = linkage_check(path, code, symbols, exports)
            except AUDIT_ERRORS as error:
                result["linkage"] = verdict(False, reason=str(error))
                symbols = {}
        else:
            result["linkage"] = not_applicable("the implementation has no benchmark shared library")
        if cell:
            scratch = directory / (path.parent.name + "-checked") if path else directory / "checked"
            result["safety"] = (checked(safety_check, workload, label, path, symbols, scratch)
                                if path else verdict(False, reason="missing cell shared library"))
        else:
            result["safety"] = not_applicable("this check applies to agentlang cells")
        result["output_stores"] = checked(output_check, workload, command, label, path, code,
                                          size, expected, directory)
    return {"rounds": rounds, "machine_conditions": verdict(before == after, before=before, after=after),
            "implementations": results,
            "status": verdict(before == after and all(
                check["status"] != "fail" for checks in results.values()
                for check in checks.values()))["status"]}


class AuditParser(argparse.ArgumentParser):
    def error(self, message):
        raise ValueError(message)


def main(argv=None):
    report = {"schema": 1, "status": "fail",
              "thresholds": {"min_batch_ns": MIN_BATCH_NS, "max_round_0_ratio": MAX_COLD_RATIO},
              "workloads": {}}
    try:
        parser = AuditParser(description=__doc__)
        parser.add_argument("upstream", type=Path, help="pinned Are We Fast Yet? checkout")
        parser.add_argument("--agentlang", type=Path, default=Path(os.environ.get(
            "AGENTLANG", kernels.ROOT / "compiler/target/release/agentlang")))
        parser.add_argument("--cpu", type=int, default=min(os.sched_getaffinity(0)))
        parser.add_argument("--workload", action="append", choices=[*kernels.CASES, "storage"],
                            help="audit a named workload (repeatable, defaults to all)")
        parser.add_argument("--rounds", type=int,
                            help="sample batches per implementation, defaulting to a full rotation")
        args = parser.parse_args(argv)
        if args.rounds is not None and args.rounds < 3:
            raise ValueError("--rounds must be at least 3")
        if args.cpu not in os.sched_getaffinity(0):
            raise ValueError(f"CPU {args.cpu} is outside the available affinity mask")
        workloads = list(dict.fromkeys(args.workload or [*kernels.CASES, "storage"]))
        tools = ["gcc", "g++", "clang", "rustc", "zig", "go", "java", "javac", "javap", "nm", "objdump", "git"]
        if "storage" in workloads:
            tools.append("node")
        missing = [tool for tool in tools if not shutil.which(tool)]
        if missing:
            raise ValueError("missing required tools: " + ", ".join(missing))
        upstream = args.upstream.resolve()
        revision = capture("git", "-C", upstream, "rev-parse", "HEAD").strip()
        if revision != kernels.UPSTREAM:
            raise ValueError("upstream checkout must be at " + kernels.UPSTREAM)
        source_dirs = ["benchmarks/C++/src", "benchmarks/Python", "benchmarks/Java/src",
                       "benchmarks/JavaScript"]
        if capture("git", "-C", upstream, "status", "--porcelain", "--", *source_dirs).strip():
            raise ValueError("upstream source directories have local changes")
        report.update(cpu=args.cpu, upstream=revision,
                      project_revision=capture("git", "-C", kernels.ROOT, "rev-parse", "HEAD").strip())
        os.sched_setaffinity(0, {args.cpu})
        with tempfile.TemporaryDirectory(prefix="al-awfy-audit-") as tmp:
            out = Path(tmp)
            if set(workloads) & kernels.CASES.keys():
                kernel_dir = out / "kernels"
                kernel_dir.mkdir()
                try:
                    commands, _, _ = kernels.build(kernel_dir, upstream, args.agentlang.resolve(),
                                                   True, kernels.java_tools(), 1000, 100, workloads)
                except AUDIT_ERRORS as error:
                    for workload in workloads:
                        if workload != "storage":
                            report["workloads"][workload] = {"status": "fail", "build_error": str(error)}
                else:
                    for workload in workloads:
                        if workload != "storage":
                            report["workloads"][workload] = implementations(
                                workload, commands[workload], kernel_dir, args.rounds)
            if "storage" in workloads:
                storage_dir = out / "storage"
                storage_dir.mkdir()
                try:
                    commands, _, _ = storage.build(storage_dir, upstream, args.agentlang.resolve(), 150, 100)
                except AUDIT_ERRORS as error:
                    report["workloads"]["storage"] = {"status": "fail", "build_error": str(error)}
                else:
                    report["workloads"]["storage"] = implementations(
                        "storage", commands, storage_dir, args.rounds)
        if all(report["workloads"][workload]["status"] == "pass" for workload in workloads):
            report["status"] = "pass"
    except AUDIT_ERRORS as error:
        report["error"] = str(error)
    print(json.dumps(report, indent=2, allow_nan=False, sort_keys=True))
    return int(report["status"] != "pass")


if __name__ == "__main__":
    sys.exit(main())
