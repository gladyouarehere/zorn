#!/usr/bin/env python3
"""Compare live CLI/host observations from GCC- and Clang-built cells."""

import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import time

ROOT = Path(__file__).resolve().parents[2]
TARGET = Path(os.environ.get("CARGO_TARGET_DIR", "target"))
if not TARGET.is_absolute():
    TARGET = ROOT / "compiler" / TARGET
ZORN = TARGET / "debug/zorn"
RUNTIME = ROOT / "runtime"
SANITIZE = "-fsanitize=address,undefined -fno-sanitize-recover=all -fno-omit-frame-pointer -g -O1"
REPORTS = (b"AddressSanitizer", b"LeakSanitizer", b"runtime error:")


def same_json(left, right):
    # Python equates booleans and integers; JSON keeps their types distinct.
    def canonical(value):
        return json.dumps(value, sort_keys=True, separators=(",", ":"), ensure_ascii=False)
    return canonical(left) == canonical(right)


def run(command, *, env=None, cwd=ROOT, status=0, timeout=120):
    p = subprocess.run([str(x) for x in command], cwd=cwd, env=env,
                       stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=timeout)
    if p.returncode != status or any(marker in p.stderr for marker in REPORTS):
        raise RuntimeError(f"{' '.join(map(str, command))}: exit {p.returncode}, expected {status}\n"
                           f"stdout:\n{p.stdout.decode(errors='replace')}\nstderr:\n{p.stderr.decode(errors='replace')}")
    return p


def build_host(cc, sanitized):
    name = f"{cc}-{'san' if sanitized else 'plain'}"
    build = f"build/diff-cc/{name}"
    jobs = int(os.environ.get("DIFF_CC_JOBS", "4"))
    if jobs < 1:
        raise ValueError("DIFF_CC_JOBS must be positive")
    print(f"building {name} host", flush=True)
    command = ["make", "-C", RUNTIME, f"-j{jobs}", f"BUILD={build}", f"CC={cc}",
               f"SANITIZE={SANITIZE if sanitized else ''}", "all"]
    run(command, timeout=600)
    host = RUNTIME / build / "zorn-host"
    if not host.is_file() or not (RUNTIME / build / "zorn-host.profile").is_file():
        raise RuntimeError(f"{name} host or its qualified profile is missing")
    return host


def exercise(cc, sanitized, host):
    with tempfile.TemporaryDirectory(prefix="zdc-", dir="/tmp") as scratch:
        tmp = Path(scratch)
        rt = tmp / "rt"
        rt.mkdir(mode=0o700)
        env = os.environ.copy()
        env.update(CC=cc, ZORN_HOST=str(host), ZORN_RUNTIME_DIR=str(rt),
                   ASAN_OPTIONS="detect_leaks=1:abort_on_error=1",
                   UBSAN_OPTIONS="halt_on_error=1:print_stacktrace=1")
        result = {}
        target = None
        pid = None

        def cli(*args, status=0):
            p = run([ZORN, "--json", *args], env=env, status=status)
            try:
                reply = json.loads(p.stdout)
            except ValueError as e:
                raise RuntimeError(f"invalid JSON from {args}: {p.stdout!r}") from e
            if reply.get("ok") is not (status == 0):
                raise RuntimeError(f"inconsistent reply from {args}: {reply}")
            return reply, p.stderr

        def state():
            reply, _ = cli("state", target, "--limit", "100000")
            value = reply["result"]
            if value["truncated"] is not False:
                raise RuntimeError(f"state unexpectedly truncated: {value}")
            return value

        def start():
            reply, _ = cli("run", ROOT / "examples/counter/counter.zorn", "--paused", "--detach")
            return reply["result"]["id"], reply["result"]["pid"]

        def stop():
            cli("stop", target)
            # The stop reply can precede process exit and the sanitizer's final report.
            deadline = time.monotonic() + 15
            while time.monotonic() < deadline:
                try:
                    status = (Path("/proc") / str(pid) / "stat").read_text()
                except FileNotFoundError:
                    return
                if status.rsplit(") ", 1)[-1].startswith("Z "):
                    return
                time.sleep(0.05)
            raise RuntimeError(f"host {pid} did not exit after stop")

        def patch(path, status=0, probation=0):
            inspect, _ = cli("inspect", target)
            live = inspect["result"]
            source = path.read_text().replace("{{ir_hash}}", live["ir_hash"])
            hashes = {t["name"]: h for h, t in live["manifest"]["types"].items()}
            source = re.sub(r"\{\{type_hash:([^{}]+)\}\}", lambda m: hashes[m[1]], source)
            patch_path = tmp / "patch.zorn"
            patch_path.write_text(source)
            reply, _ = cli("patch", target, patch_path, "--probation-ticks", str(probation), status=status)
            return reply

        try:
            # Run-once output and a synchronous trap before the process is ready.
            hello = tmp / "hello.zorn"
            hello.write_text('println("Hello, world!");\n')
            p = run([ZORN, "run", hello], env=env)
            if p.stdout != b"Hello, world!\n" or p.stderr:
                raise RuntimeError(f"hello output: stdout={p.stdout!r}, stderr={p.stderr!r}")
            result["hello"] = {"stdout": p.stdout.decode(), "stderr": p.stderr.decode(), "exit": p.returncode}
            binary = tmp / "binary.zorn"
            binary.write_text('''extern "C" fn zorn_stdout_write(in b: Bytes, at: usize, n: usize) caps [stdout] -> i64;
let mut b = bytes_new();
bytes_push(inout b, 65);
bytes_push(inout b, 0);
bytes_push(inout b, 255);
assert zorn_stdout_write(in b, 0, 3) == 3;
''')
            p = run([ZORN, "run", binary], env=env)
            if p.stdout != b"A\0\xff" or p.stderr:
                raise RuntimeError(f"binary output: stdout={p.stdout!r}, stderr={p.stderr!r}")
            result["binary_output"] = {"stdout_hex": p.stdout.hex(), "stderr_hex": p.stderr.hex(), "exit": p.returncode}
            hello.write_text('println("before");\nassert false;\nprintln("after");\n')
            reply, output = cli("run", hello, status=4)
            if not output.startswith(b"before\n") or reply["error"]["code"] != "E_INIT_FAILED":
                raise RuntimeError(f"trapping output: {output!r}, {reply}")
            fault = reply["error"]["details"]["fault"]
            if fault["trap"] != "TRAP_ASSERT":
                raise RuntimeError(f"expected TRAP_ASSERT: {fault}")
            host_error = json.loads(output.removeprefix(b"before\n"))
            if not same_json(host_error["error"]["details"]["fault"], fault):
                raise RuntimeError(f"host and CLI trap records differ: {host_error}, {reply}")
            result["output_before_trap"] = {"output": output.decode(), "fault": fault}

            # A real host: code patch, trapping probation rollback, then state migration.
            target, pid = start()
            cli("tick", target, "1")
            result["baseline"] = state()
            if not same_json(result["baseline"]["value"], {"count": 42, "step_size": 1}):
                raise RuntimeError(f"wrong baseline: {result['baseline']}")
            patch(ROOT / "examples/counter/patch_code_only.zorn")
            cli("tick", target, "1")
            result["code_patch"] = state()
            fixtures = ROOT / "tests/e2e/counter/fixtures"
            reply = patch(fixtures / "patch_write999_trap.zorn", status=4, probation=1)
            error = reply["error"]
            if error["code"] != "E_PROBATION_TRAP" or error["details"]["rolled_back"] is not True:
                raise RuntimeError(f"expected probation rollback: {error}")
            result["probation"] = {"code": error["code"], "fault": error["details"]["fault"], "state": state()}
            if not same_json(result["probation"]["state"], result["code_patch"]):
                raise RuntimeError("probation changed the reflected state")
            patch(fixtures / "patch_multiplier.zorn")
            result["migration"] = state()
            cli("tick", target, "1")
            result["migration_after_tick"] = state()
            if not same_json(result["migration_after_tick"]["value"], {"count": 50, "step_size": 1, "multiplier": 3}):
                raise RuntimeError(f"wrong migrated state: {result['migration_after_tick']}")
            stop()
            target = None

            # A failed migration retains the old state and its exact trap location.
            target, pid = start()
            before = state()
            reply = patch(fixtures / "patch_migrate_trap.zorn", status=4)
            error = reply["error"]
            if error["code"] != "E_MIGRATION_TRAP" or error["details"]["rolled_back"] is not False:
                raise RuntimeError(f"expected migration rejection: {error}")
            result["migration_trap"] = {"code": error["code"], "fault": error["details"]["fault"], "state": state()}
            if not same_json(result["migration_trap"]["state"], before):
                raise RuntimeError("failed migration changed the reflected state")
        finally:
            if target is not None:
                stop()
            # Detached hosts write their reports here. Do not silently drop sanitizer findings.
            for path in rt.glob("*.log"):
                data = path.read_bytes()
                if any(marker in data for marker in REPORTS):
                    raise RuntimeError(f"sanitizer report in {path.name}:\n{data.decode(errors='replace')}")
        return result


def main():
    for sanitized in (False, True):
        mode = "ASan+UBSan host" if sanitized else "optimized host"
        observations = {}
        for cc in ("gcc", "clang"):
            host = build_host(cc, sanitized)
            print(f"running {cc} {mode} end-to-end workloads", flush=True)
            observations[cc] = exercise(cc, sanitized, host)
        if not same_json(observations["gcc"], observations["clang"]):
            raise RuntimeError(f"{mode} observations differ\nGCC: {json.dumps(observations['gcc'], indent=2, sort_keys=True)}\n"
                               f"Clang: {json.dumps(observations['clang'], indent=2, sort_keys=True)}")
        print(f"end-to-end: GCC and Clang {mode} observations match", flush=True)


if __name__ == "__main__":
    try:
        main()
    except (OSError, RuntimeError, subprocess.TimeoutExpired, ValueError) as error:
        sys.exit(f"test-diff-cc: {error}")
