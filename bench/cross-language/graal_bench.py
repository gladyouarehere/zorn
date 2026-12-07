#!/usr/bin/env python3
"""Compare HotSpot, GraalVM JIT, Native Image and native agentlang on Linux."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import select
import signal
import statistics
import subprocess
import sys
import tempfile
import time
from datetime import datetime, timezone

sys.path.insert(0, str(Path(__file__).resolve().parent))
import application_bench as applications
import http_load_bench as http
import run as common
from go_bench import RSS_MARKER

HERE = common.HERE
ROOT = common.ROOT
JAVA_SOURCES = ("GraalBench.java", "CrossLanguageJava.java", "word_count/Count.java", "http_load/JdkServer.java")
HOTSPOT_FLAGS = ("-XX:+TieredCompilation", "-XX:+UseG1GC", "-Xlog:gc:stderr:uptimemillis,level,tags")
JVMCI_FLAGS = ("-XX:+UnlockExperimentalVMOptions", "-XX:+EnableJVMCI", "-XX:+UseJVMCICompiler")
IMAGE_FLAGS = ("--no-fallback", "-O2", "-march=compatibility", "--parallelism=1")
AGENTLANG = "agentlang AOT"
HOTSPOT = "OpenJDK HotSpot"
GRAAL_JIT = "GraalVM CE JIT"
SERIAL = "Native Image Serial"
G1 = "Native Image G1"
# The kernels validated against GraalVM; run.CASES also holds kernels this comparison does not cover.
KERNELS = {name: common.CASES[name] for name in ("sieve", "queens", "mandelbrot")}


def sha(data):
    return hashlib.sha256(data).hexdigest()


def checked(command, **kwargs):
    result = subprocess.run(command, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                            text=True, timeout=600, **kwargs)
    if result.returncode:
        raise RuntimeError(f"{command[0]} exited {result.returncode}:\n{result.stdout}")
    return result.stdout.strip()


def rss_log(log):
    detail, marker, peak = log.rpartition(RSS_MARKER)
    if not marker or not peak.strip().isdigit() or int(peak) <= 0:
        raise RuntimeError(f"missing peak RSS measurement: {log}")
    return int(peak), detail.strip()


class MeasuredProcess:
    """One native RSS launcher and a child with a bounded output protocol."""

    def __init__(self, launcher, command, env):
        self.launcher = launcher
        self.command = command
        self.env = env
        self.buffer = bytearray()

    def __enter__(self):
        self.stderr = tempfile.TemporaryFile(mode="w+t", encoding="utf-8")
        self.start = time.perf_counter_ns()
        try:
            self.process = subprocess.Popen([self.launcher, *self.command], env=self.env, bufsize=0,
                                            stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                            stderr=self.stderr, start_new_session=True)
        except BaseException:
            self.stderr.close()
            raise
        return self

    def send(self, data):
        self.process.stdin.write(data)

    def frame(self, delimiter=b"\n"):
        deadline = time.monotonic() + 60
        fd = self.process.stdout.fileno()
        while (end := self.buffer.find(delimiter)) == -1:
            if not select.select([fd], [], [], max(0, deadline - time.monotonic()))[0]:
                raise TimeoutError(f"{self.command[0]}: timed out waiting for benchmark output")
            data = os.read(fd, 65536)
            if not data:
                self.stderr.seek(0)
                raise RuntimeError(f"{self.command[0]}: ended before reporting a result: "
                                   f"{bytes(self.buffer)!r}\n{self.stderr.read()}")
            self.buffer.extend(data)
        value = bytes(self.buffer[:end])
        del self.buffer[:end + len(delimiter)]
        return value

    def finish(self):
        self.process.stdin.close()
        self.process.stdin = None
        stdout, _ = self.process.communicate(timeout=60)
        self.stderr.seek(0)
        log = self.stderr.read()
        if self.process.returncode or stdout or self.buffer:
            raise RuntimeError(f"{self.command[0]} exited {self.process.returncode}: "
                               f"{bytes(self.buffer) + stdout!r}\n{log}")
        peak, detail = rss_log(log)
        return {"peak_rss_kib": peak, "stderr": detail.splitlines()}

    def __exit__(self, *_):
        try:
            if self.process.poll() is None:
                try:
                    os.killpg(self.process.pid, signal.SIGKILL)
                except ProcessLookupError:
                    pass
                self.process.wait()
        finally:
            if self.process.stdin is not None:
                self.process.stdin.close()
            self.process.stdout.close()
            self.stderr.close()


def build_java(out, upstream, launcher, ce, g1):
    classes = out / "classes"
    source = upstream / "benchmarks/Java/src"
    flags = ["--release", "21"]
    start = time.perf_counter_ns()
    checked(["javac", *flags, "-d", classes, *(source / f"{name}.java"
            for name in ("Benchmark", "Sieve", "Queens", "Mandelbrot")), *(HERE / name for name in JAVA_SOURCES)])
    build_ns = time.perf_counter_ns() - start
    class_build = {"version": checked(["javac", "--version"]), "flags": flags, "build_ns": build_ns}
    entry = ["-cp", classes, "GraalBench"]
    commands = {HOTSPOT: ["java", *HOTSPOT_FLAGS, *entry]}
    toolchains = {HOTSPOT: {"version": checked(["java", "--version"]), "flags": HOTSPOT_FLAGS, "gc": "G1"}}
    if ce:
        java = ce / "bin/java"
        commands[GRAAL_JIT] = [java, *HOTSPOT_FLAGS, *JVMCI_FLAGS, *entry]
        toolchains[GRAAL_JIT] = {"version": checked([java, "--version"]),
                                 "flags": [*HOTSPOT_FLAGS, *JVMCI_FLAGS], "gc": "G1"}
    for label, home, gc in ((SERIAL, ce, "serial"), (G1, g1, "G1")):
        if home is None:
            continue
        compiler = home / "bin/native-image"
        binary = out / f"native-{gc.lower()}"
        flags = [*IMAGE_FLAGS, f"--gc={gc}"]
        version = checked([compiler, "--version"])
        print(f"Building {label}", file=sys.stderr, flush=True)
        start = time.perf_counter_ns()
        log = checked([launcher, compiler, *flags, *entry, "-o", binary], cwd=out)
        build_ns = time.perf_counter_ns() - start
        peak, _ = rss_log(log)
        toolchains[label] = {"version": version, "flags": flags, "gc": gc, "build_ns": build_ns,
                             "build_peak_rss_kib": peak, "binary_bytes": binary.stat().st_size,
                             "binary_sha256": sha(binary.read_bytes())}
        commands[label] = [binary]
    return commands, toolchains, class_build


def build_word_worker(out):
    """Run the shipped word-count body once per input byte, with fresh locals."""
    original = ROOT / "examples/word-count/word-count.al"
    helpers, tail = original.read_text().split("\nif arg_count() > 1 {", 1)
    body = "if arg_count() > 1 {" + tail
    source = out / "word-worker.al"
    source.write_text(helpers + '''
let mut command = bytes_new();
bytes_push(inout command, 0);
while true {
    let count = al_stdin_read(inout command, 0, 1);
    if count == 0 { break; }
    if count == -4 { continue; }
    if count != 1 { exit(1); }
''' + "\n".join("    " + line for line in body.splitlines()) + '''
    if !write_all(in command, true) { exit(1); }
}
''')
    project = out / "word-worker.alproj"
    project.write_text(json.dumps({"format": "agentlang.project/v3", "sources": [source.name],
                                   "libraries": [os.path.relpath(ROOT / "stdlib/textmap/counts.alproj", out)]}))
    return project


def build_agentlang(out, cli):
    env = {**os.environ, "CC": "gcc", "AGENTLANG_RUNTIME_DIR": str(out / "rt"),
           "AGENTLANG_FILES_ROOT": str(out)}
    runtime = out / "runtime"
    checked(["make", "-C", ROOT / "runtime", f"BUILD={runtime}", "CC=gcc", "all"], env=env)
    host = runtime / "agentlang-host"
    bench_host = common.build_host(out)
    sources = {name: HERE / (name + ".al") for name in KERNELS}
    sources.update(word_count=build_word_worker(out), http=ROOT / "examples/http-server.alproj")
    binaries, bundles = {}, {}
    for name, source in sources.items():
        bundle = out / f"{name}.albundle"
        start = time.perf_counter_ns()
        checked([cli, "--json", "build", source, "-o", bundle], env=env)
        build_ns = time.perf_counter_ns() - start
        manifest = json.loads((bundle / "manifest.json").read_text())
        binaries[name] = binary = bundle / manifest["binary"]
        bundles[name] = {"build_ns": build_ns, "binary_bytes": binary.stat().st_size,
                         **{key: manifest[key] for key in ("ir_hash", "bundle_hash", "compiler_version", "build")}}
    flags = ["--socket-dir", env["AGENTLANG_RUNTIME_DIR"]]
    return {
        **{name: [bench_host, "step", binaries[name]] for name in KERNELS},
        "word_count": [host, binaries["word_count"], *flags, "--arg", "input.txt"],
        "http": [host, binaries["http"], *flags, "--grant", "poll,tcp"],
    }, {"gc": "none", "bundles": bundles,
        "host_binary_bytes": {"awfy": bench_host.stat().st_size, "linux_io": host.stat().st_size}}, env


def kernel_sample(child, expected, warmup, samples, agent):
    first_line = child.frame()
    cold_ns = time.perf_counter_ns() - child.start
    first = json.loads(first_line)
    last = json.loads(child.frame())
    if (first.get("result"), last.get("result_final")) != (expected, expected):
        raise ValueError(f"kernel oracle mismatch: expected {expected}, got {first} and {last}")
    curve = [] if agent else last["warmup_ns"]
    steady = last["ns_per_step"] if agent else last["steady_ns"]
    if len(steady) != samples or (not agent and
                                  (len(curve) != warmup or curve[0] != first["first_ns"])):
        raise ValueError("unexpected kernel sample counts")
    return {**first, "result_final": last["result_final"], "cold_process_ns": cold_ns,
            "warmup_ns": curve, "steady_ns": steady}


def word_sample(child, expected, warmup, samples, agent):
    curve, steady = [], []
    for i in range(warmup + samples):
        start = time.perf_counter_ns()
        child.send(b"\0")
        answer = child.frame(b"\0")
        end = time.perf_counter_ns()
        if answer != expected:
            raise ValueError(f"word-count oracle mismatch: expected {sha(expected)}, got {sha(answer)}")
        if i == 0:
            cold_ns = end - child.start
        (curve if i < warmup else steady).append(end - start)
    if agent:
        child.process.stdin.close()
        ready = json.loads(child.frame())
        if not (ready.get("ready") and ready.get("run_once")):
            raise ValueError(f"word-count host did not complete its run-once program: {ready}")
    return {"output_sha256": sha(answer), "cold_process_ns": cold_ns, "first_ns": curve[0],
            "warmup_ns": curve, "steady_ns": steady}


def http_sample(child, body, warmup, samples, agent):
    line = child.frame()
    startup = time.perf_counter_ns() - child.start
    if agent:
        control = json.loads(line)["socket"]
        initial = http.rpc(control, "state")["value"]
        port = initial["port"]
        if initial["requests"] != 0:
            raise ValueError(f"unexpected initial server counters: {initial}")
    else:
        prefix, port_string = line.split()
        if prefix != b"PORT":
            raise ValueError(f"unexpected server readiness: {line!r}")
        port = int(port_string)
    first, _, _ = http.phase(port, 1, 1, "close", body)
    cold = time.perf_counter_ns() - child.start
    curve = first
    if warmup > 1:
        times, _, _ = http.phase(port, 1, warmup - 1, "close", body)
        curve.extend(times)
    steady, elapsed, _ = http.phase(port, 1, samples, "close", body)
    total = warmup + samples
    if agent:
        state = http.rpc(control, "state")["value"]
        # The response can reach the client just before the host updates its counters.
        deadline = time.monotonic() + 10
        while state["active"] and time.monotonic() < deadline:
            time.sleep(0.001)
            state = http.rpc(control, "state")["value"]
        if (state["accepted"], state["completed"], state["active"]) != (total, total, 0):
            raise ValueError(f"invalid agentlang connection counters: {state}")
        count = state["requests"]
        http.rpc(control, "shutdown")
    else:
        child.send(b"stats\n")
        prefix, value = child.frame().split()
        if prefix != b"COUNT":
            raise ValueError("expected HTTP request counter")
        count = int(value)
        child.send(b"stop\n")
    if count != total:
        raise ValueError(f"HTTP request oracle mismatch: expected {total}, got {count}")
    return {"response_body_sha256": sha(body), "verified_responses": count,
            "cold_startup_ns": startup, "cold_process_ns": cold, "first_ns": first[0],
            "warmup_ns": curve, "steady_ns": steady, "steady_requests_per_second": samples * 1e9 / elapsed}


def warmup_stable(curve):
    if len(curve) < 150:
        return None
    windows = [statistics.median(curve[end - 50:end])
               for end in range(len(curve) - 100, len(curve) + 1, 50)]
    return max(windows) <= min(windows) * 1.10


def summarize(runs, startup_key):
    summary = {"cold_process_ns": common.stats([run["cold_process_ns"] for run in runs]),
               "peak_rss_kib": common.stats([run["peak_rss_kib"] for run in runs]),
               "steady_ns": common.stats([ns for run in runs for ns in run["steady_ns"]])}
    if startup_key != "cold_process_ns":
        summary[startup_key] = common.stats([run[startup_key] for run in runs])
    return {"runs": runs, **summary}


def compare(out, args):
    upstream = args.upstream.resolve()
    if common.output("git", "-C", upstream, "rev-parse", "HEAD") != common.UPSTREAM:
        raise ValueError(f"expected AWFY checkout at {common.UPSTREAM}")
    launcher = out / "storage_rss"
    checked(["gcc", *common.steady.HOST_FLAGS, HERE / "storage_rss.c", "-o", launcher])
    agent, agent_build, env = build_agentlang(out, args.agentlang.resolve())
    java, toolchains, class_build = build_java(out, upstream, launcher, args.graalvm, args.g1_graalvm)
    toolchains[AGENTLANG] = agent_build
    (out / "rt").mkdir(mode=0o700)
    data, words = applications.TEXT.encode(), applications.word_fixture(applications.TEXT)
    fixture = out / "input.txt"
    fixture.write_bytes(data)
    body = http.body_for(3)

    labels = [AGENTLANG, *java]
    rounds = args.rounds or 2 * len(labels)
    orders = [common.rotation(labels, i) for i in range(rounds)]
    conditions = common.conditions(args.cpu)
    workloads = {}
    for name in agent:
        print(f"Measuring {name}", file=sys.stderr, flush=True)
        runs = {label: [] for label in labels}
        if name in KERNELS:
            size, expected, *_ = KERNELS[name]
            if common.sweep.ORACLES[name](size)[0] != expected:
                raise ValueError(f"{name}: independent oracle disagrees with the AWFY result")
            oracle = {"size": size, "result": expected}
        elif name == "word_count":
            oracle = {"input_bytes": len(data), "input_sha256": sha(data), "output_sha256": sha(words)}
        else:
            oracle = {"status": 200, "http_version": "1.1", "connection": "close",
                      "response_body_sha256": sha(body)}
        for order in orders:
            for label in order:
                native = label == AGENTLANG
                command = agent[name] if native else java[label]
                if name in KERNELS:
                    if native:
                        cmd = [*command, "--size", size, "--expect-f64", expected, 0,
                               "--validate", 1, "--report-first", "--steps", 1,
                               "--warmup", args.warmup - 1, "--samples", args.samples]
                    else:
                        cmd = [*command, "awfy", name, size, expected, args.warmup, args.samples]
                    measure, expected_value = kernel_sample, expected
                elif name == "word_count":
                    cmd = command if native else [*command, "word-count", fixture]
                    measure, expected_value = word_sample, words
                else:
                    cmd = command if native else [*command, "http", len(body), 1]
                    measure, expected_value = http_sample, body
                with MeasuredProcess(launcher, list(map(str, cmd)), env) as child:
                    result = measure(child, expected_value, args.warmup, args.samples, native)
                    result.update(child.finish())
                result["warmup_stable"] = warmup_stable(result["warmup_ns"])
                runs[label].append(result)
        startup_key = "cold_startup_ns" if name == "http" else "cold_process_ns"
        summary = {label: summarize(batch, startup_key) for label, batch in runs.items()}
        workloads[name] = {"oracle": oracle, "modes": summary, "startup_metric": startup_key,
                           "native_image_over_agentlang": {
                               label: {metric: summary[label][metric]["median"] / summary[AGENTLANG][metric]["median"]
                                       for metric in (startup_key, "peak_rss_kib", "steady_ns")}
                               for label in (SERIAL, G1) if label in summary}}
    if conditions != common.conditions(args.cpu):
        raise RuntimeError("machine settings changed during the timed runs")
    sources = [Path(__file__), ROOT / "bench/docker/Dockerfile", ROOT / "bench/harness/bench_host.c",
               ROOT / "examples/word-count/word-count.al", ROOT / "examples/http-server.al",
               *(HERE / name for name in (*JAVA_SOURCES, "application_bench.py", "http_load_bench.py",
                                           "run.py", "storage_rss.c", *(f"{name}.al" for name in KERNELS)))]
    return {"schema": "agentlang.graal-bench/v1", "cpu": args.cpu, "conditions": conditions,
            "recorded_utc": datetime.now(timezone.utc).isoformat(),
            "revision": common.output("git", "-C", ROOT, "rev-parse", "HEAD"), "awfy_revision": common.UPSTREAM,
            "source_sha256": {str(path.relative_to(ROOT)): sha(path.read_bytes()) for path in sources},
            "warmup": args.warmup, "samples": args.samples, "order": orders, "toolchains": toolchains,
            "java_class_build": class_build, "workloads": workloads}


def env_path(name):
    value = os.environ.get(name)
    return Path(value) if value else None


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("upstream", type=Path, nargs="?", default=env_path("AWFY_CHECKOUT"))
    parser.add_argument("--agentlang", type=Path,
                        default=env_path("AGENTLANG") or ROOT / "compiler/target/release/agentlang")
    parser.add_argument("--graalvm", type=Path, default=env_path("GRAALVM_HOME"))
    parser.add_argument("--g1-graalvm", type=Path, default=env_path("GRAALVM_G1_HOME"))
    parser.add_argument("--cpu", type=int, default=min(os.sched_getaffinity(0)))
    parser.add_argument("--rounds", type=int, help="default: two balanced rotations")
    parser.add_argument("--warmup", type=int, default=1000, help="calls per process including the first")
    parser.add_argument("--samples", type=int, default=200, help="timed calls per process after warmup")
    args = parser.parse_args()
    if args.upstream is None:
        parser.error("provide the pinned AWFY checkout or set AWFY_CHECKOUT")
    if min(args.warmup, args.samples) < 1 or (args.rounds is not None and args.rounds < 1):
        parser.error("warmup, samples and rounds must be positive")
    if args.cpu not in os.sched_getaffinity(0):
        parser.error(f"CPU {args.cpu} is outside the available affinity mask")
    for field in ("graalvm", "g1_graalvm"):
        if (home := getattr(args, field)) is not None:
            setattr(args, field, home.resolve())
    os.sched_setaffinity(0, {args.cpu})
    with tempfile.TemporaryDirectory(prefix="al-graal-") as tmp:
        report = compare(Path(tmp), args)
    print(json.dumps(report, indent=2, sort_keys=True))


if __name__ == "__main__":
    main()
