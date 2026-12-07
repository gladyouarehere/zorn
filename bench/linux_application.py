#!/usr/bin/env python3
"""Measure the shipped Linux applications against fixed, independently checked outputs."""
import concurrent.futures
from collections import Counter
from contextlib import contextmanager
import hashlib
import json
import math
import os
from pathlib import Path
import platform
import select
import signal
import socket
import subprocess
import tempfile
import threading
import time

ROOT = Path(__file__).resolve().parents[1]
TMP = Path(os.environ["E2E_TMP"])
CLI = Path(os.environ["AGENTLANG"])
HOST = Path(os.environ["AGENTLANG_HOST"])
HELPER = TMP / "game-x11"
SAMPLES = 20
FRAMES = 24
ROUNDS = 20
REQUESTS = 8
EDITS = 20
WORDS = 4096
WORD_PREFIXES = ("café", "β", "東京", "мир", "नमस्ते", "mañana", "🍀", "plain")
BUDGETS = {
    "game_input_to_present_p95_ms": 50.0,
    "server_throughput_median_requests_s": 100.0,
    "server_request_p95_ms": 100.0,
    "cli_startup_p95_ms": 100.0,
    "word_count_elapsed_p95_ms": 3000.0,
    "word_count_peak_rss_kib": 131072,
    "edit_to_visible_p95_ms": 3000.0,
}


def command(*args):
    p = subprocess.run([str(CLI), "--json", *map(str, args)], capture_output=True, timeout=120)
    if p.returncode:
        raise RuntimeError(f"agentlang {args}: {p.returncode}: {p.stdout!r} {p.stderr!r}")
    reply = json.loads(p.stdout)
    if not reply["ok"]:
        raise RuntimeError(f"agentlang {args}: {reply}")
    return reply["result"]


def rpc(path, method, params=None):
    request = {"v": 1, "id": "perf", "method": method, "params": params or {}}
    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as conn:
        conn.settimeout(10)
        conn.connect(str(path))
        conn.sendall(json.dumps(request).encode() + b"\n")
        with conn.makefile("rb") as stream:
            reply = json.loads(stream.readline())
    if not reply["ok"]:
        raise RuntimeError(f"{method}: {reply}")
    return reply["result"]


@contextmanager
def cell(source, *options):
    started = command("run", source, *options, "--detach")
    try:
        yield started
    finally:
        stopped = command("stop", started["id"])
        if not stopped["stopped"]:
            raise RuntimeError(f"host did not stop: {stopped}")


def distribution(values):
    values = sorted(values)
    return {"samples": len(values), "min": values[0], "median": values[len(values) // 2],
            "p95": values[math.ceil(0.95 * len(values)) - 1], "max": values[-1]}


def x11(display, server_pid, *args):
    return subprocess.check_output([str(HELPER), display, str(server_pid), *map(str, args)],
                                   timeout=10).decode().strip()


def measure_game(display, server_pid):
    with cell(ROOT / "examples/grid-runner/game.al", "--paused", "--grant", "window,sound") as game:
        path = game["socket"]
        rpc(path, "tick", {"count": 1})
        try:
            window = x11(display, server_pid, "find")
        except subprocess.CalledProcessError as error:
            state = rpc(path, "state")["value"]
            raise RuntimeError(f"game window not found; display_error={state['display_error']}, "
                               f"closed={state['closed']}, window={state['window']}") from error
        x11(display, server_pid, "pixel", window, 2, 6, "green")
        frames = []
        for i in range(FRAMES + 2):
            key, x, previous = ("Right", 3, 2) if i % 2 == 0 else ("Left", 2, 3)
            start = time.monotonic_ns()
            x11(display, server_pid, "key", window, key)
            deadline = time.monotonic() + 5
            while True:
                rpc(path, "tick", {"count": 1})
                state = rpc(path, "state")["value"]
                if state["input_count"] == i + 1:
                    break
                if state["input_count"] > i + 1 or time.monotonic() >= deadline:
                    raise RuntimeError(f"game did not process exactly one input: {state}")
                time.sleep(0.001)
            if (state["player"], state["score"], state["last_key"], state["display_error"],
                    state["sound_error"], state["closed"]) != (
                    {"x": x, "y": 6}, 0, 79 if key == "Right" else 80, 0, 0, False):
                raise RuntimeError(f"game state differs from the recorded movement: {state}")
            x11(display, server_pid, "pixel", window, x, 6, "green")
            elapsed = (time.monotonic_ns() - start) / 1e6
            x11(display, server_pid, "pixel", window, previous, 6, "black")
            if i >= 2:
                frames.append(elapsed)
        return distribution(frames)


def response(body):
    return (f"HTTP/1.1 200 OK\r\nContent-Length: {len(body)}\r\n"
            "Connection: close\r\n\r\n").encode() + body


def exchange(address, expected):
    start = time.monotonic_ns()
    with socket.create_connection(address, timeout=10) as conn:
        conn.sendall(b"GET / HTTP/1.1\r\nHost: perf\r\n\r\n")
        chunks = []
        while True:
            chunk = conn.recv(4096)
            if not chunk:
                break
            chunks.append(chunk)
    elapsed = (time.monotonic_ns() - start) / 1e6
    actual = b"".join(chunks)
    if actual != expected:
        raise RuntimeError(f"HTTP response differs: {actual!r}")
    return elapsed


def traffic(address, expected):
    barrier = threading.Barrier(2)

    def client():
        barrier.wait(timeout=10)
        return [exchange(address, expected) for _ in range(REQUESTS)]

    with concurrent.futures.ThreadPoolExecutor(max_workers=2) as pool:
        start = time.monotonic_ns()
        jobs = [pool.submit(client) for _ in range(2)]
        timings = [t for job in jobs for t in job.result()]
        seconds = (time.monotonic_ns() - start) / 1e9
    return len(timings) / seconds, timings


def measure_server():
    with cell(ROOT / "examples/http-server.alproj", "--grant", "poll,tcp") as server:
        path = server["socket"]
        initial = rpc(path, "state")["value"]
        if initial["requests"] != 0 or not 0 < initial["port"] <= 65535:
            raise RuntimeError(f"unexpected initial server state: {initial}")
        address = ("127.0.0.1", initial["port"])
        rates, latencies = [], []
        for i in range(ROUNDS + 1):
            rate, timing = traffic(address, response(b"ok\n"))
            if i:
                rates.append(rate)
                latencies.extend(timing)
        after = rpc(path, "state")["value"]
        count = (ROUNDS + 1) * 2 * REQUESTS
        if (after["requests"], after["accepted"], after["completed"], after["active"]) != (count, count, count, 0):
            raise RuntimeError(f"server did not account for all requests: {after}")

        template = (ROOT / "examples/http-server/handler.al").read_text()
        if template.count("Content-Length: 5") != 1 or template.count(r"live\n") != 1:
            raise RuntimeError("the recorded handler patch changed")
        old = template.replace("Content-Length: 5", "Content-Length: 3").replace(r"live\n", r"ok\n")
        patch = TMP / "handler.al"
        edits = []
        for i in range(EDITS + 1):
            live = i % 2 == 0
            current = rpc(path, "inspect", {"brief": True})
            patch.write_text((template if live else old).replace("{{ir_hash}}", current["ir_hash"]))
            start = time.monotonic_ns()
            result = command("patch", server["id"], patch, "--probation-ticks", "0")
            if result["migrated"]:
                raise RuntimeError(f"handler-only edit unexpectedly migrated state: {result}")
            exchange(address, response(b"live\n" if live else b"ok\n"))
            elapsed = (time.monotonic_ns() - start) / 1e6
            state = rpc(path, "state")["value"]
            if (state["port"], state["listener"]) != (initial["port"], initial["listener"]):
                raise RuntimeError("live edit replaced the server listener")
            os.kill(server["pid"], 0)
            if i:
                edits.append(elapsed)
        return distribution(rates), distribution(latencies), distribution(edits)


def timed_process(args, data=b"", timeout=60):
    with tempfile.TemporaryFile() as stdin, tempfile.TemporaryFile() as stdout, tempfile.TemporaryFile() as stderr:
        stdin.write(data)
        stdin.seek(0)
        start = time.monotonic_ns()
        process = subprocess.Popen(args, stdin=stdin, stdout=stdout, stderr=stderr)
        pidfd = None
        try:
            pidfd = os.pidfd_open(process.pid)
            poller = select.poll()
            poller.register(pidfd, select.POLLIN)
            if not poller.poll(math.ceil(timeout * 1000)):
                raise TimeoutError
            _, status, usage = os.wait4(process.pid, 0)
            process.returncode = os.waitstatus_to_exitcode(status)
            elapsed = (time.monotonic_ns() - start) / 1e6
        except BaseException as error:
            if process.returncode is None:
                try:
                    if pidfd is None:
                        # pidfd_open failed before we could reap the child.
                        os.kill(process.pid, signal.SIGKILL)
                    else:
                        # A signal may arrive just after wait4 reaps the child. The pidfd
                        # still names that process even if its numeric PID is reused.
                        signal.pidfd_send_signal(pidfd, signal.SIGKILL)
                except ProcessLookupError:
                    pass
                try:
                    _, status, _ = os.wait4(process.pid, 0)
                except ChildProcessError:
                    process.returncode = -signal.SIGKILL
                else:
                    process.returncode = os.waitstatus_to_exitcode(status)
            if isinstance(error, TimeoutError):
                raise RuntimeError(f"timed command exceeded {timeout:g} seconds: {args}") from error
            raise
        finally:
            if pidfd is not None:
                os.close(pidfd)
        stdout.seek(0)
        stderr.seek(0)
        out, err = stdout.read(), stderr.read()
        if process.returncode or err:
            raise RuntimeError(f"timed command failed: {args}: {process.returncode} {out!r} {err!r}")
        return elapsed, usage.ru_maxrss, out


def word_count_fixture():
    words = [f"{WORD_PREFIXES[i % len(WORD_PREFIXES)]}{i:04d}" for i in range(WORDS)]
    repeated = words[::2]
    text = " ".join(words) + "\n" + " ".join(reversed(repeated)) + "\n"
    counts = Counter(words + repeated)
    expected = "".join(f"{word}\t{counts[word]}\n" for word in sorted(counts)).encode()
    return text.encode(), expected, len(counts), len(words) + len(repeated)


def measure_cli():
    bundle = TMP / "word-count.albundle"
    command("build", ROOT / "examples/word-count/word-count.alproj", "-o", bundle)
    data, expected, unique_words, tokens = word_count_fixture()
    startup, elapsed, rss = [], [], []
    explain = None
    for i in range(SAMPLES + 1):
        t, _, output = timed_process([str(CLI), "--json", "explain", "E_USAGE"])
        reply = json.loads(output)
        if not reply["ok"] or reply["result"]["code"] != "E_USAGE" or (explain is not None and output != explain):
            raise RuntimeError(f"CLI startup result changed: {reply}")
        explain = output
        duration, memory, actual = timed_process([str(CLI), "run", str(bundle), "--"], data)
        if actual != expected:
            raise RuntimeError(f"word-count output differs: {actual!r}")
        if i:
            startup.append(t)
            elapsed.append(duration)
            rss.append(memory)
    return distribution(startup), distribution(elapsed), distribution(rss), {
        "bytes": len(data), "unique_words": unique_words, "tokens": tokens,
        "sha256": hashlib.sha256(data).hexdigest(),
        "output_sha256": hashlib.sha256(expected).hexdigest(),
    }


def first_line(*args):
    return subprocess.check_output(args, text=True).splitlines()[0]


def start_process(args, name, processes, **kwargs):
    with (TMP / f"{name}.log").open("wb") as log:
        proc = subprocess.Popen(args, stdout=log, stderr=log, **kwargs)
    processes.append(proc)
    return proc


def wait_socket(path, process):
    deadline = time.monotonic() + 10
    while not path.is_socket():
        if process.poll() is not None or time.monotonic() >= deadline:
            raise RuntimeError(f"provider did not create {path}")
        time.sleep(0.01)


def x_display_in_use(number):
    """Whether display NUMBER may belong to another X server (see tests/e2e/lib/xvfb.sh)."""
    lock, path = Path(f"/tmp/.X{number}-lock"), Path(f"/tmp/.X11-unix/X{number}")
    if lock.exists() or lock.is_symlink() or path.exists() or path.is_symlink():
        return True
    names = {str(path), f"@{path}"}
    lines = Path("/proc/net/unix").read_text().splitlines()[1:]
    return any(len(fields) >= 8 and fields[7] in names for fields in map(str.split, lines))


def x_display_ready(number, pid):
    """Whether Xvfb PID holds the lock of display NUMBER and listens on its socket."""
    try:
        owner = Path(f"/tmp/.X{number}-lock").read_text().strip()
    except OSError:
        return False
    if not owner.isdigit() or int(owner) != pid:
        return False
    path = f"/tmp/.X11-unix/X{number}"
    lines = Path("/proc/net/unix").read_text().splitlines()[1:]
    return any(len(fields) >= 8 and fields[7] == path and fields[3] == "00010000"
               for fields in map(str.split, lines))


def start_private_xvfb(processes):
    """Starts Xvfb on a random free high display and returns (process, ":N").

    Never `Xvfb -displayfd`: it skips the lock check and can take and later unlink the desktop's
    display socket. An explicit display makes Xvfb take /tmp/.XN-lock atomically before it creates
    a socket, so a display that is in use, or won by a concurrent test, makes it exit and another
    number is tried. The same rule as tests/e2e/lib/xvfb.sh.
    """
    failures = []
    for attempt in range(20):
        number = 1000 + int.from_bytes(os.urandom(2), "little") % 30000
        if x_display_in_use(number):
            continue
        xvfb = start_process(["Xvfb", f":{number}", "-screen", "0", "640x480x24", "-nolisten", "tcp", "-noreset"],
                             "xvfb", processes)
        deadline = time.monotonic() + 10
        while xvfb.poll() is None and time.monotonic() < deadline:
            if x_display_ready(number, xvfb.pid):
                return xvfb, f":{number}"
            time.sleep(0.01)
        if xvfb.poll() is None:
            xvfb.terminate()
            xvfb.wait()
        processes.remove(xvfb)
        failures.append(f":{number} (attempt {attempt + 1}): {(TMP / 'xvfb.log').read_text(errors='replace')}")
    raise RuntimeError("Xvfb did not start on a private display\n" + "\n".join(failures))


def main():
    available = sorted(os.sched_getaffinity(0))
    cpu = available[0]
    os.sched_setaffinity(0, {cpu})
    cpuinfo = Path("/proc/cpuinfo").read_text()
    model = next(line.split(":", 1)[1].strip() for line in cpuinfo.splitlines() if line.startswith("model name"))
    machine = {"system": platform.platform(), "cpu_model": model, "cpu": cpu,
               "original_affinity": available, "cc": first_line("cc", "--version"),
               "rustc": first_line("rustc", "--version"), "python": platform.python_version(),
               "revision": first_line("git", "-C", str(ROOT), "rev-parse", "HEAD"),
               "worktree_dirty": bool(subprocess.check_output(
                   ["git", "-C", str(ROOT), "status", "--porcelain", "--untracked-files=normal"])),
               "benchmark_sha256": hashlib.sha256(Path(__file__).read_bytes()).hexdigest(),
               "cli_sha256": hashlib.sha256(CLI.read_bytes()).hexdigest(),
               "host_sha256": hashlib.sha256(HOST.read_bytes()).hexdigest(),
               "build": os.environ.get("AGENTLANG_PERF_BUILD", "unspecified toolchain and provider builds")}
    processes = []
    try:
        xvfb, display = start_private_xvfb(processes)
        os.environ.update({"DISPLAY": display, "SDL_VIDEODRIVER": "x11", "XAUTHORITY": str(TMP / "Xauthority"),
                           "AGENTLANG_WINDOW_SOCKET": str(TMP / "window.sock"),
                           "AGENTLANG_SOUND_SOCKET": str(TMP / "sound.sock")})
        window = start_process([str(TMP / "agentlang-window")], "window", processes)
        sound = start_process([str(TMP / "agentlang-sound"), "--capture", str(TMP / "sound.pcm")], "sound", processes)
        wait_socket(TMP / "window.sock", window)
        wait_socket(TMP / "sound.sock", sound)
        game = measure_game(display, xvfb.pid)
        throughput, latency, edit = measure_server()
        startup, elapsed, rss, dataset = measure_cli()
    except Exception as error:
        logs = "\n".join(f"{name}: {(TMP / f'{name}.log').read_text(errors='replace')}"
                         for name in ("xvfb", "window", "sound") if (TMP / f"{name}.log").exists())
        raise RuntimeError(f"{error}\n{logs}") from error
    finally:
        for process in reversed(processes):
            if process.poll() is None:
                process.terminate()
            try:
                process.wait(timeout=5)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait()

    observed = {"game_input_to_present_p95_ms": game["p95"],
                "server_throughput_median_requests_s": throughput["median"],
                "server_request_p95_ms": latency["p95"], "cli_startup_p95_ms": startup["p95"],
                "word_count_elapsed_p95_ms": elapsed["p95"], "word_count_peak_rss_kib": rss["max"],
                "edit_to_visible_p95_ms": edit["p95"]}
    within = {key: (value >= BUDGETS[key] if key == "server_throughput_median_requests_s"
                    else value <= BUDGETS[key]) for key, value in observed.items()}
    print(json.dumps({"machine": machine, "dataset": dataset, "budgets": BUDGETS,
                      "observed": observed, "within_budget": within,
                      "game_input_to_present_ms": game, "server_requests_per_s": throughput,
                      "server_request_ms": latency, "cli_startup_ms": startup,
                      "word_count_elapsed_ms": elapsed, "word_count_peak_rss_kib": rss,
                      "edit_to_visible_ms": edit}, sort_keys=True))


if __name__ == "__main__":
    main()
