"""Generate and measure equivalent compiler-scaling projects in the benchmark container."""

import argparse
import hashlib
import json
import math
import os
from pathlib import Path
import shutil
import statistics
import subprocess
import sys
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]
SIZES = (500, 2500, 10000, 50000)
LANGUAGES = ("gcc", "clang", "rustc", "go", "javac")
MASK = (1 << 64) - 1


def put(path, lines):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text("\n".join(lines) + "\n", encoding="utf-8")


def project_shape(target):
    """Return module counts and extra executable lines for exactly target physical AL lines."""
    module_count = {500: 4, 2500: 8, 10000: 16, 50000: 32}[target]
    # Each function contributes eleven declaration lines and one call in its module runner.
    # Account for the root and module runners with a trial rendering, then fill the remainder
    # with executable additions in the first function, never comments or blank padding.
    count = max(module_count, target // 12)
    while True:
        counts = [count // module_count + (i < count % module_count) for i in range(module_count)]
        lines = sum(len(v) for v in al_sources(counts, 0).values())
        if lines <= target:
            return counts, target - lines
        count -= 1
        if count < module_count:
            raise ValueError("size is too small for the module graph")


def function_al(i, extra=0, edited=False):
    add, factor, mask, yes, no = parameters(i)
    if edited:
        add += 1
    return [f"pub fn work_{i}(x: u64) -> u64 {{", "    let mut v = x;",
            f"    v = wrapping_add(v, {add}u64);", f"    v = wrapping_mul(v, {factor}u64);",
            *(["    v = wrapping_add(v, 1u64);"] * extra),
            f"    if v & {mask}u64 == 0u64 {{", f"        v = wrapping_add(v, {yes}u64);",
            "    } else {", f"        v = v ^ {no}u64;", "    }", "    return v;", "}"]


def parameters(index):
    return 1 + index % 7, 3 + 2 * (index % 5), 1 << (index % 3), 2 + index % 5, 1 + index % 7


def al_sources(counts, extra, edited=False):
    root = [*(f"import m{i};" for i in range(len(counts))), "import small;", "import signed;",
            "enum Mode { Idle, Ready(u64), Failed(u64) }",
            "enum Status { Cold, Active(u64), Rejected(u64) }",
            "struct Metrics { events: u64, status: Status }",
            "struct State { value: u64, mode: Mode, small: small::Box, signed: signed::Box, metrics: Metrics }",
            "cell workload { state: State; caps: []; }",
            "fn workload.init() -> State {",
            "    return State { value: 7u64, mode: Mode::Idle, small: small::Box { value: 5u64 }, signed: signed::Box { value: -2i64 }, metrics: Metrics { events: 0u64, status: Status::Cold } };",
            "}", "fn workload.step(inout s: State, dt: f64) -> void {",
            "    let mut v = wrapping_add(s.value, small::get(in s.small));",
            "    if signed::get(in s.signed) < 0i64 { v = wrapping_add(v, 1u64); }",
            "    match s.mode {", "        Mode::Idle => { v = wrapping_add(v, 1u64); }",
            "        Mode::Ready(n) => { v = wrapping_add(v, n); }",
            "        Mode::Failed(n) => { v = v ^ n; }", "    }",
            "    match s.metrics.status {", "        Status::Cold => { v = wrapping_add(v, s.metrics.events); }",
            "        Status::Active(n) => { v = wrapping_add(v, n); }",
            "        Status::Rejected(n) => { v = v ^ n; }", "    }"]
    root += [f"    v = m{i}::run(v);" for i in range(len(counts))]
    root += ["    s.value = v;", "    s.mode = Mode::Ready(v);",
             "    s.metrics.events = wrapping_add(s.metrics.events, 1u64);",
             "    s.metrics.status = Status::Active(v);", "}"]
    result = {"root.al": root, "box.al": ["pub struct Box { value: Element }",
                                           "pub fn get(in b: Box) -> Element { return b.value; }"]}
    for module, count in enumerate(counts):
        lines = [f"import m{module - 1};"] if module else []
        for i in range(count):
            lines += function_al(i, extra if (module, i) == (0, 0) else 0,
                                 edited and (module, i) == (0, 0))
        lines += ["pub fn run(x: u64) -> u64 {", "    let mut v = x;"]
        if module:
            lines.append(f"    v = m{module - 1}::work_0(v);")
        lines += [f"    v = work_{i}(v);" for i in range(count)]
        lines += ["    return v;", "}"]
        result[f"m{module}.al"] = lines
    return result


def write_al(directory, counts, extra, edited=False):
    directory.mkdir(parents=True)
    sources = al_sources(counts, extra, edited)
    for name, lines in sources.items():
        put(directory / name, lines)
    manifests = []
    units = [{"name": None, "members": [str(directory / "root.al")], "libraries": [], "element_type": None}]
    for i in range(len(counts)):
        name = f"m{i}"
        manifest = {"format": "agentlang.project/v2", "name": name, "sources": [f"{name}.al"]}
        if i:
            manifest["libraries"] = [f"m{i - 1}.alproj"]
        (directory / f"{name}.alproj").write_text(json.dumps(manifest), encoding="utf-8")
        manifests.append(f"{name}.alproj")
        units.append({"name": name, "members": [str(directory / f"{name}.al")],
                      "libraries": [i] if i else [], "element_type": None})
    for name, element in (("small", "u64"), ("signed", "i64")):
        manifest = {"format": "agentlang.project/v2", "name": name, "element_type": element,
                    "sources": ["box.al"]}
        (directory / f"{name}.alproj").write_text(json.dumps(manifest), encoding="utf-8")
        manifests.append(f"{name}.alproj")
        units.append({"name": name, "members": [str(directory / "box.al")],
                      "libraries": [], "element_type": element})
    units[0]["libraries"] = list(range(1, len(units)))
    project = directory / "project.alproj"
    project.write_text(json.dumps({"format": "agentlang.project/v2", "sources": ["root.al"],
                                   "libraries": manifests}), encoding="utf-8")
    patch_function = function_al(0, extra, edited=True)
    patch_function[0] = patch_function[0].replace("work_0(", "m0::work_0(")
    patch = "patch workload base ##BASE# {\n" + "\n".join(patch_function) + "\n}\n"
    config = directory / "scaling.json"
    config.write_text(json.dumps({"units": units, "patch": patch}), encoding="utf-8")
    digest = hashlib.sha256()
    for name in sorted(sources):
        digest.update(name.encode() + b"\0" + (directory / name).read_bytes())
    return {"project": project, "config": config, "source_sha256": digest.hexdigest(),
            "loc": sum(map(len, sources.values()))}


def expected_value(counts, extra, edited=False):
    def apply(v, module, index):
        add, factor, mask, yes, no = parameters(index)
        if edited and (module, index) == (0, 0):
            add += 1
        v = (v + add) & MASK
        v = (v * factor + (extra if (module, index) == (0, 0) else 0)) & MASK
        return ((v + yes) & MASK) if v & mask == 0 else v ^ no

    v = 14  # initial state, specialized boxes, and the Idle arm
    for module, count in enumerate(counts):
        if module:
            v = apply(v, module - 1, 0)
        for i in range(count):
            v = apply(v, module, i)
    return v


def references(directory, counts, extra):
    """Create the same call graph and arithmetic in C, Rust, Go and Java modules."""
    directory.mkdir(parents=True)
    for i, count in enumerate(counts):
        c, rust, go, java = ['#include "workload.h"'], [], ["package main"], [f"final class Module{i} {{"]
        for j in range(count):
            e = extra if (i, j) == (0, 0) else 0
            add, factor, mask, yes, no = parameters(j)
            c += [f"uint64_t m{i}_f{j}(uint64_t x) {{", "  uint64_t v = x;", f"  v += {add};", f"  v *= {factor};",
                  *(["  v += 1;"] * e), f"  if ((v & {mask}) == 0) {{ v += {yes}; }} else {{ v ^= {no}; }}", "  return v;", "}"]
            rust += [f"pub fn f{j}(x: u64) -> u64 {{", "  let mut v = x;", f"  v = v.wrapping_add({add});",
                     f"  v = v.wrapping_mul({factor});", *(["  v = v.wrapping_add(1);"] * e),
                     f"  if v & {mask} == 0 {{ v = v.wrapping_add({yes}); }} else {{ v ^= {no}; }}", "  v", "}"]
            go += [f"func m{i}_f{j}(x uint64) uint64 {{", "  v := x", f"  v += {add}", f"  v *= {factor}",
                   *(["  v += 1"] * e), f"  if v & {mask} == 0 {{ v += {yes} }} else {{ v ^= {no} }}", "  return v", "}"]
            java += [f"  static long f{j}(long x) {{", "    long v = x;", f"    v += {add};", f"    v *= {factor};",
                     *(["    v += 1;"] * e), f"    if ((v & {mask}) == 0) {{ v += {yes}; }} else {{ v ^= {no}; }}",
                     "    return v;", "  }"]
        c += [f"uint64_t m{i}_run(uint64_t v) {{", *([f"  v = m{i-1}_f0(v);"] if i else []),
              *[f"  v = m{i}_f{j}(v);" for j in range(count)], "  return v;", "}"]
        rust += ["pub fn run(mut v: u64) -> u64 {", *([f"  v = crate::m{i-1}::f0(v);"] if i else []),
                 *[f"  v = f{j}(v);" for j in range(count)], "  v", "}"]
        go += [f"func m{i}_run(v uint64) uint64 {{", *([f"  v = m{i-1}_f0(v)"] if i else []),
               *[f"  v = m{i}_f{j}(v)" for j in range(count)], "  return v", "}"]
        java += ["  static long run(long v) {", *([f"    v = Module{i-1}.f0(v);"] if i else []),
                 *[f"    v = f{j}(v);" for j in range(count)], "    return v;", "  }", "}"]
        put(directory / "c" / f"m{i}.c", c)
        put(directory / "rust" / f"m{i}.rs", rust)
        put(directory / "go" / f"m{i}.go", go)
        put(directory / "java" / f"Module{i}.java", java)
    put(directory / "c" / "workload.h", ["#include <stdint.h>", "#include <stdio.h>",
        *[f"uint64_t m{i}_run(uint64_t); uint64_t m{i}_f0(uint64_t);" for i in range(len(counts))]])
    put(directory / "c" / "main.c", ['#include "workload.h"',
        "typedef struct { int tag; union { uint64_t ready, failed; } payload; } Mode;",
        "typedef struct { int tag; union { uint64_t active, rejected; } payload; } Status;",
        "typedef struct { uint64_t events; Status status; } Metrics;",
        "typedef struct { uint64_t value; } BoxU;", "typedef struct { int64_t value; } BoxI;",
        "typedef struct { uint64_t value; Mode mode; BoxU small; BoxI signed_box; Metrics metrics; } State;",
        "int main(void) {", "  State s = {.value=7, .mode={.tag=0}, .small={5}, .signed_box={-2}, .metrics={.events=0, .status={.tag=0}}};",
        "  uint64_t v = s.value + s.small.value;", "  if (s.signed_box.value < 0) { v += 1; }",
        "  switch (s.mode.tag) { case 0: v += 1; break; case 1: v += s.mode.payload.ready; break; default: v ^= s.mode.payload.failed; }",
        "  switch (s.metrics.status.tag) { case 0: v += s.metrics.events; break; case 1: v += s.metrics.status.payload.active; break; default: v ^= s.metrics.status.payload.rejected; }",
        *[f"  v = m{i}_run(v);" for i in range(len(counts))],
        '  s.value = v; s.mode.tag = 1; s.mode.payload.ready = v; s.metrics.events += 1; s.metrics.status.tag = 1; s.metrics.status.payload.active = v; printf("%llu\\n", (unsigned long long)s.value);', "  return 0;", "}"])
    put(directory / "rust" / "main.rs", [*[f"mod m{i};" for i in range(len(counts))],
        "#[derive(Clone, Copy)] enum Mode { Idle, Ready(u64), Failed(u64) }",
        "#[derive(Clone, Copy)] enum Status { Cold, Active(u64), Rejected(u64) }",
        "struct Metrics { events: u64, status: Status }", "struct Boxed<T> { value: T }",
        "struct State { value: u64, mode: Mode, small: Boxed<u64>, signed: Boxed<i64>, metrics: Metrics }",
        "fn main() {", "  let mut s = State { value: 7, mode: Mode::Idle, small: Boxed { value: 5 }, signed: Boxed { value: -2 }, metrics: Metrics { events: 0, status: Status::Cold } };",
        "  let mut v = s.value.wrapping_add(s.small.value);", "  if s.signed.value < 0 { v = v.wrapping_add(1); }",
        "  v = match s.mode { Mode::Idle => v.wrapping_add(1), Mode::Ready(n) => v.wrapping_add(n), Mode::Failed(n) => v ^ n };",
        "  v = match s.metrics.status { Status::Cold => v.wrapping_add(s.metrics.events), Status::Active(n) => v.wrapping_add(n), Status::Rejected(n) => v ^ n };",
        *[f"  v = m{i}::run(v);" for i in range(len(counts))],
        '  s.value = v; s.mode = Mode::Ready(v); s.metrics.events += 1; s.metrics.status = Status::Active(v); println!("{}", s.value);', "}"])
    put(directory / "go" / "go.mod", ["module example.com/scaling", "go 1.21"])
    put(directory / "go" / "main.go", ["package main", 'import "fmt"',
        "type Box[T any] struct { value T }", "type Mode struct { tag uint8; payload uint64 }",
        "type Status struct { tag uint8; payload uint64 }", "type Metrics struct { events uint64; status Status }",
        "type State struct { value uint64; mode Mode; small Box[uint64]; signed Box[int64]; metrics Metrics }",
        "func main() {", "  s := State{7, Mode{0, 0}, Box[uint64]{5}, Box[int64]{-2}, Metrics{0, Status{0, 0}}}",
        "  v := s.value + s.small.value", "  if s.signed.value < 0 { v += 1 }",
        "  switch s.mode.tag { case 0: v += 1; case 1: v += s.mode.payload; default: v ^= s.mode.payload }",
        "  switch s.metrics.status.tag { case 0: v += s.metrics.events; case 1: v += s.metrics.status.payload; default: v ^= s.metrics.status.payload }",
        *[f"  v = m{i}_run(v)" for i in range(len(counts))],
        "  s.value = v; s.mode = Mode{1, v}; s.metrics.events += 1; s.metrics.status = Status{1, v}; fmt.Println(s.value)", "}"])
    put(directory / "java" / "Main.java", ["public class Main {",
        "  static final class Box<T> { T value; Box(T value) { this.value = value; } }",
        "  static final class Mode { int tag; long payload; Mode(int tag, long payload) { this.tag = tag; this.payload = payload; } }",
        "  static final class Status { int tag; long payload; Status(int tag, long payload) { this.tag = tag; this.payload = payload; } }",
        "  static final class Metrics { long events; Status status; }",
        "  static final class State { long value; Mode mode; Box<Long> small, signed; Metrics metrics; }",
        "  public static void main(String[] args) {", "    State s = new State(); s.value = 7; s.mode = new Mode(0, 0); s.small = new Box<>(5L); s.signed = new Box<>(-2L); s.metrics = new Metrics(); s.metrics.status = new Status(0, 0);",
        "    long v = s.value + s.small.value;", "    if (s.signed.value < 0) { v += 1; }",
        "    switch (s.mode.tag) { case 0: v += 1; break; case 1: v += s.mode.payload; break; default: v ^= s.mode.payload; }",
        "    switch (s.metrics.status.tag) { case 0: v += s.metrics.events; break; case 1: v += s.metrics.status.payload; break; default: v ^= s.metrics.status.payload; }",
        *[f"    v = Module{i}.run(v);" for i in range(len(counts))],
        "    s.value = v; s.mode = new Mode(1, v); s.metrics.events += 1; s.metrics.status = new Status(1, v); System.out.println(Long.toUnsignedString(s.value));", "  }", "}"])


def run_checked(command, *, cwd=None, env=None):
    result = subprocess.run([str(x) for x in command], cwd=cwd, env=env, text=True,
                            stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    if result.returncode:
        raise RuntimeError(f"command failed ({result.returncode}): {command}\n{result.stdout}\n{result.stderr}")
    return result.stdout


def timed(command, *, cwd=None, env=None):
    """wait4 supplies the peak of the largest process, including reaped compiler children."""
    with tempfile.TemporaryFile() as stdout, tempfile.TemporaryFile() as stderr:
        start = time.monotonic_ns()
        child = subprocess.Popen([str(x) for x in command], cwd=cwd, env=env, stdout=stdout, stderr=stderr)
        _, status, usage = os.wait4(child.pid, 0)
        elapsed = time.monotonic_ns() - start
        child.returncode = os.waitstatus_to_exitcode(status)
        stdout.seek(0)
        stderr.seek(0)
        out = stdout.read().decode("utf-8", errors="replace")
        err = stderr.read().decode("utf-8", errors="replace")
        if child.returncode:
            raise RuntimeError(f"command failed ({child.returncode}): {command}\n{out}\n{err}")
        return {"elapsed_ns": elapsed, "peak_rss_kib": usage.ru_maxrss}, out


def cli_json(cli, *args, env=None):
    output = run_checked([cli, "--json", *args], env=env)
    result = json.loads(output)
    if not result.get("ok"):
        raise ValueError(f"agentlang failed: {result}")
    return result["result"]


def ensure_helper():
    run_checked(["cargo", "build", "--release", "--locked", "--offline", "--manifest-path",
                 ROOT / "bench/latency/Cargo.toml", "--bin", "al-bench-scaling"])
    target = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "compiler/target"))
    return (target / "release/al-bench-scaling").resolve()


def build_host(scratch):
    build = scratch / "runtime"
    run_checked(["make", "-C", ROOT / "runtime", f"BUILD={build}", "all"])
    return build / "agentlang-host"


def validate_agent(cli, host, bundle, expected, scratch):
    runtime = scratch / "rt"
    runtime.mkdir(exist_ok=True, mode=0o700)
    env = dict(os.environ, AGENTLANG_HOST=str(host), AGENTLANG_RUNTIME_DIR=str(runtime))
    result = cli_json(cli, "run", bundle, "--detach", "--paused", "--step-deadline-ms", "60000", env=env)
    target = result["id"]
    try:
        tick = cli_json(cli, "tick", target, "1", env=env)
        if tick["ticks_run"] != 1:
            raise ValueError(f"agentlang did not finish one step: {tick}")
        state = cli_json(cli, "state", target, "--path", "value", env=env)
        if state["value"] != expected:
            raise ValueError(f"agentlang result {state['value']} != {expected}")
        mode = cli_json(cli, "state", target, "--path", "mode", env=env)
        if mode["value"] != {"Ready": expected}:
            raise ValueError(f"agentlang payload enum mismatch: {mode}")
        metrics = cli_json(cli, "state", target, "--path", "metrics", env=env)
        if metrics["value"] != {"events": 1, "status": {"Active": expected}}:
            raise ValueError(f"agentlang nested state mismatch: {metrics}")
    finally:
        cli_json(cli, "stop", target, env=env)


def compile_reference(language, base, out, round_index):
    src = base / ({"gcc": "c", "clang": "c", "rustc": "rust", "go": "go", "javac": "java"}[language])
    out.mkdir(parents=True, exist_ok=True)
    binary = out / ("program-" + language)
    env = os.environ.copy()
    if language in ("gcc", "clang"):
        command = [language, "-std=c17", "-O2", *sorted(src.glob("*.c")), "-o", binary]
        execute = [binary]
    elif language == "rustc":
        command = ["rustc", "--edition=2021", "-O", "-Awarnings", src / "main.rs", "-o", binary]
        execute = [binary]
    elif language == "go":
        # A changing, unused constant invalidates only this package; the standard library cache
        # remains warm. Otherwise go build would time a cached executable after the first run.
        put(src / "nonce.go", ["package main", f"const buildNonce = {round_index}"])
        env.update(GOTOOLCHAIN="local", GOPROXY="off", GOSUMDB="off")
        command = ["go", "build", "-o", binary, "."]
        execute = [binary]
    else:
        classes = out / "classes"
        if classes.exists():
            shutil.rmtree(classes)
        classes.mkdir()
        command = ["javac", "-d", classes, *sorted(src.glob("*.java"))]
        execute = ["java", "-cp", classes, "Main"]
    sample, _ = timed(command, cwd=src, env=env)
    return sample, execute, src


def stats(samples, loc):
    times = [s["elapsed_ns"] / 1e6 for s in samples]
    median = statistics.median(times)
    p95 = sorted(times)[math.ceil(len(times) * .95) - 1]
    return {"samples": samples, "median_ms": median, "p95_ms": p95,
            "lines_per_second": loc * 1000 / median, "peak_rss_kib": max(s["peak_rss_kib"] for s in samples)}


def source_lines(path, suffixes):
    return sum(len(p.read_text(encoding="utf-8").splitlines()) for p in path.iterdir()
               if p.suffix in suffixes and p.name != "nonce.go")


def cpu_model(cpu):
    for block in Path("/proc/cpuinfo").read_text(encoding="utf-8").split("\n\n"):
        fields = dict(line.split(":", 1) for line in block.splitlines() if ":" in line)
        fields = {key.strip(): value.strip() for key, value in fields.items()}
        if fields.get("processor") == str(cpu):
            return fields.get("model name", "unknown")
    return "unknown"


def run_size(target, args, cli, helper, host, scratch):
    counts, extra = project_shape(target)
    area = scratch / f"s{target}"
    base = write_al(area / "base", counts, extra)
    edited = write_al(area / "edited", counts, extra, edited=True)
    assert base["loc"] == edited["loc"] == target
    references(area / "references", counts, extra)
    base_check = cli_json(cli, "check", base["project"])
    edited_check = cli_json(cli, "check", edited["project"])
    base_hash = base_check["ir_hash"]
    edited_hash = edited_check["ir_hash"]
    diff = cli_json(cli, "diff", base["project"], edited["project"])
    if diff["base_ir_hash"] != base_hash or diff["ir_hash"] != edited_hash or diff["text"].count("fn m0::work_0(") != 1:
        raise ValueError(f"edit did not produce the expected single-function patch: {diff}")
    # Check that the derived patch contains exactly one function, not an accidental extra edit.
    if sum(line.lstrip().startswith(("fn ", "pub fn ")) for line in diff["text"].splitlines()) != 1:
        raise ValueError("derived patch replaces more than one function")
    expected = expected_value(counts, extra)
    # Warm the Go standard-library cache even when --warmup=0; each timed build still
    # recompiles the generated package because compile_reference changes its nonce.
    _, go_probe, _ = compile_reference("go", area / "references", area / "out", -1)
    if int(run_checked(go_probe).strip()) != expected:
        raise ValueError("Go warm-up output differs from the oracle")
    samples = {}
    loc_by_language = {}
    stage_meta = None
    for iteration in range(args.warmup + args.rounds):
        print(f"{target} LOC: round {iteration + 1}/{args.warmup + args.rounds}", file=sys.stderr, flush=True)
        collect = iteration >= args.warmup
        stages = run_checked([helper, base["config"], edited_hash, area / "stages"])
        records = [json.loads(line) for line in stages.splitlines()]
        stage_meta = records.pop()
        if stage_meta["base_ir_hash"] != base_hash or stage_meta["edited_ir_hash"] != edited_hash:
            raise ValueError("stage harness disagrees with CLI project composition")
        ir_parts = {}
        for record in records:
            if record["error"]:
                raise ValueError(f"stage failed: {record}")
            sample = {"elapsed_ns": record["elapsed_ns"],
                      "peak_rss_kib": max(record["self_peak_rss_kib"], record["child_peak_rss_kib"]),
                      "self_peak_rss_kib": record["self_peak_rss_kib"],
                      "child_peak_rss_kib": record["child_peak_rss_kib"]}
            if collect:
                samples.setdefault(record["stage"], []).append(sample)
                if record["stage"] in ("al-ir-lower", "al-ir-finalize"):
                    ir_parts[record["stage"]] = sample
        if collect:
            if len(ir_parts) != 2:
                raise ValueError("missing IR stage")
            samples.setdefault("al-ir", []).append({
                "elapsed_ns": sum(s["elapsed_ns"] for s in ir_parts.values()),
                "peak_rss_kib": max(s["peak_rss_kib"] for s in ir_parts.values())})
        order = ["agentlang", *LANGUAGES]
        pivot = iteration % len(order)
        for language in order[pivot:] + order[:pivot]:
            if language == "agentlang":
                bundle = area / f"build-{iteration}.albundle"
                sample, output = timed([cli, "--json", "build", base["project"], "-o", bundle])
                result = json.loads(output)
                if not result.get("ok") or result["result"]["ir_hash"] != base_hash:
                    raise ValueError(f"full build differs from checked base: {result}")
                validate_agent(cli, host, bundle, expected, scratch)
                loc_by_language[language] = target
            else:
                sample, execute, source = compile_reference(language, area / "references", area / "out", iteration)
                actual = int(run_checked(execute).strip())
                if actual != expected:
                    raise ValueError(f"{language}: {actual} != {expected}")
                suffixes = {"gcc": {".c", ".h"}, "clang": {".c", ".h"},
                            "rustc": {".rs"}, "go": {".go"}, "javac": {".java"}}[language]
                loc_by_language[language] = source_lines(source, suffixes)
            if collect:
                samples.setdefault("full-build-" + language, []).append(sample)
    results = {name: stats(values, loc_by_language[name.removeprefix("full-build-")]
                           if name.startswith("full-build-") else target)
               for name, values in samples.items()}
    return {"loc": target, "module_count": len(counts) + 2, "function_count": sum(counts),
            "extra_operations": extra, "source_sha256": base["source_sha256"],
            "base_ir_hash": base_hash, "edited_ir_hash": edited_hash,
            "expected_state_value": expected, "source_lines_by_language": loc_by_language,
            "generated_c_bytes": stage_meta["generated_c_bytes"], "stages": results,
            "patch_to_full_build_median": results["patch-check-codegen-compile"]["median_ms"] /
                results["full-build-agentlang"]["median_ms"]}


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cpu", type=int, default=min(os.sched_getaffinity(0)))
    parser.add_argument("--sizes", nargs="+", type=int, choices=SIZES, default=list(SIZES))
    parser.add_argument("--rounds", type=int, default=5)
    parser.add_argument("--warmup", type=int, default=1)
    args = parser.parse_args(argv)
    if args.rounds < 1 or args.warmup < 0 or len(set(args.sizes)) != len(args.sizes):
        parser.error("rounds must be positive, warmup nonnegative, and sizes distinct")
    os.sched_setaffinity(0, {args.cpu})
    cli = Path(os.environ.get("AGENTLANG", ROOT / "compiler/target/release/agentlang")).resolve()
    if not cli.is_file():
        raise FileNotFoundError(f"agentlang binary missing: {cli}")
    helper = ensure_helper()
    versions = {}
    for tool, flag in (("gcc", "--version"), ("clang", "--version"), ("rustc", "--version"),
                       ("go", "version"), ("javac", "-version")):
        versions[tool] = run_checked([tool, flag]).splitlines()[0]
    with tempfile.TemporaryDirectory(prefix="al-scale-", dir="/tmp") as temp:
        scratch = Path(temp)
        host = build_host(scratch)
        host_sha256 = hashlib.sha256(host.read_bytes()).hexdigest()
        cases = [run_size(size, args, cli, helper, host, scratch) for size in args.sizes]
    uname = os.uname()
    report = {"schema": "agentlang.compiler-scaling/v1", "cpu": args.cpu, "cpu_model": cpu_model(args.cpu),
              "kernel": uname.release, "machine": uname.machine,
              "git_revision": run_checked(["git", "-C", ROOT, "rev-parse", "HEAD"]).strip(),
              "rounds": args.rounds,
              "warmup": args.warmup, "versions": versions,
              "agentlang_sha256": hashlib.sha256(cli.read_bytes()).hexdigest(),
              "host_sha256": host_sha256, "helper_sha256": hashlib.sha256(helper.read_bytes()).hexdigest(),
              "benchmark_source_sha256": {str(path.relative_to(ROOT)): hashlib.sha256(path.read_bytes()).hexdigest()
                  for path in (ROOT / "bench/check_scaling.py", ROOT / "bench/compiler_scaling.py",
                               ROOT / "bench/latency/src/scaling.rs")},
              "method": {"time": "monotonic wall time; p95 is nearest rank",
                         "rss": "Linux wait4/getrusage maximum RSS of the largest process, KiB; not summed process-tree memory",
                         "stages": "forked after prerequisites; self and child peaks reported separately",
                         "patch": "one function changed; full merged-program verification, no cache; base IR already available",
                         "full_build": "fresh CLI project build with C compilation, stack and symbol qualification",
                         "references": "fresh optimized builds; Go standard library cache warm and project package rebuilt",
                         "loc": "physical unique source lines, excluding manifests and Go cache nonce"},
              "cases": cases}
    print(json.dumps(report, indent=2))


if __name__ == "__main__":
    main()
