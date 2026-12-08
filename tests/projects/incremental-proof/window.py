#!/usr/bin/env python3
"""Compare cold and warm live edits using pixels observed on a retained X11 window."""

import argparse
import ctypes
from contextlib import ExitStack
import json
import os
from pathlib import Path
import select
import subprocess
import tempfile
import threading
import time

from native import ROOT, cli, environment, phases


def stop(process):
    if process.poll() is None:
        process.terminate()
        try:
            process.wait(timeout=3)
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait()


def sources(directory):
    source = (ROOT / "examples/render.zorn").read_text()
    source = source.replace("    closed: bool,", "    closed: bool,\n    frames: u64,")
    source = source.replace("last_error: 0, closed: false", "last_error: 0, closed: false, frames: 0")
    source = source.replace("    let event = zorn_window_next(s.window);", "    s.frames = s.frames + 1;\n    let event = zorn_window_next(s.window);")
    source = source.replace("red(x, y)", "pulse_39(truncate<u8>(s.frames % 2) * 255)")
    source += "\n" + "\n".join(
        f"fn pulse_{i}(v: u8) -> u8 {{ return {'v' if i == 0 else f'pulse_{i - 1}(v)'}; }}"
        for i in range(40)) + "\n"
    base, edited = directory / "base.zorn", directory / "edited.zorn"
    base.write_text(source)
    edited.write_text(source.replace("if x == y { return 255; }", "if x != y { return 255; }"))
    return base, edited


class Observer:
    def __init__(self, display, xid):
        x = self.x = ctypes.CDLL("libX11.so.6")
        x.XOpenDisplay.argtypes = [ctypes.c_char_p]
        x.XOpenDisplay.restype = ctypes.c_void_p
        x.XGetImage.argtypes = [ctypes.c_void_p, ctypes.c_ulong, ctypes.c_int, ctypes.c_int,
                                ctypes.c_uint, ctypes.c_uint, ctypes.c_ulong, ctypes.c_int]
        x.XGetImage.restype = ctypes.c_void_p
        x.XGetPixel.argtypes = [ctypes.c_void_p, ctypes.c_int, ctypes.c_int]
        x.XGetPixel.restype = ctypes.c_ulong
        x.XDestroyImage.argtypes = [ctypes.c_void_p]
        x.XCloseDisplay.argtypes = [ctypes.c_void_p]
        self.display = x.XOpenDisplay(display.encode())
        if not self.display:
            raise RuntimeError("could not connect X11 observer")
        self.xid = int(xid)
        self.samples = []
        self.error = None
        self.done = threading.Event()
        self.thread = threading.Thread(target=self.watch)
        self.thread.start()

    def watch(self):
        try:
            while not self.done.is_set():
                image = self.x.XGetImage(self.display, self.xid, 80, 60, 1, 1, 0xffffffffffffffff, 2)
                if not image:
                    raise RuntimeError("retained X11 window could not be sampled")
                pixel = self.x.XGetPixel(image, 0, 0) & 0xffffff
                self.x.XDestroyImage(image)
                self.samples.append((time.monotonic_ns(), pixel))
                time.sleep(.002)
        except Exception as error:
            self.error = error

    def close(self):
        self.done.set()
        self.thread.join()
        self.x.XCloseDisplay(self.display)
        if self.error:
            raise self.error

    def wait(self, predicate):
        deadline = time.monotonic() + 15
        while time.monotonic() < deadline:
            if self.error:
                raise self.error
            if predicate(self.samples):
                return
            time.sleep(.01)
        raise RuntimeError(f"X11 observations did not arrive: {self.samples[-10:]}")


def transitions(samples):
    return [(t, pixel) for i, (t, pixel) in enumerate(samples) if i == 0 or pixel != samples[i - 1][1]]


def one(binary, host, helper, compiler, area, cold):
    base, edited = sources(area)
    env = environment(area, compiler, host, cold)
    env.update(SDL_VIDEODRIVER="x11", SDL_RENDER_DRIVER="software", XAUTHORITY=str(area / "Xauthority"),
               ZORN_WINDOW_SOCKET=str(area / "window.sock"))
    with ExitStack() as stack:
        script = r'''
. "$1"
trap 'if [ -n "$xvfb_pid" ]; then kill "$xvfb_pid" 2>/dev/null; wait "$xvfb_pid"; fi; exit' TERM INT
xvfb_start "$2" -screen 0 640x480x24 -nolisten tcp -noreset || exit 1
printf '%s %s\n' "$xvfb_display" "$xvfb_pid"
wait "$xvfb_pid"
'''
        display = subprocess.Popen(["sh", "-c", script, "xvfb", str(ROOT / "tests/e2e/lib/xvfb.sh"), str(area)], stdout=subprocess.PIPE, text=True)
        stack.callback(display.stdout.close)
        stack.callback(stop, display)
        if not select.select([display.stdout], [], [], 12)[0]:
            raise RuntimeError("Xvfb did not start")
        env["DISPLAY"], xvfb_pid = display.stdout.readline().split()
        log = stack.enter_context((area / "window.log").open("wb"))
        provider = subprocess.Popen([ROOT / "providers/window/build/zorn-window"], env=env, stdout=log, stderr=subprocess.STDOUT)
        stack.callback(stop, provider)
        deadline = time.monotonic() + 10
        while not Path(env["ZORN_WINDOW_SOCKET"]).is_socket():
            if provider.poll() is not None or time.monotonic() >= deadline:
                raise RuntimeError(f"window provider did not start: {(area / 'window.log').read_text()}")
            time.sleep(.01)
        bundle = area / "base.zornbundle"
        cli(binary, env, "build", base, "-o", bundle)
        started = cli(binary, env, "run", bundle, "--detach", "--grant", "window", "--tick-ms", "16", "--step-deadline-ms", "60000")
        target = started["id"]
        stack.callback(cli, binary, env, "stop", target)
        xid = subprocess.check_output([helper, env["DISPLAY"], xvfb_pid, "find"], env=env, text=True, timeout=10).strip()
        observer = Observer(env["DISPLAY"], xid)
        stack.callback(observer.close)
        observer.wait(lambda rows: len(transitions(rows)) >= 5)
        before = cli(binary, env, "state", target, "--depth", "10")["value"]
        timings = area / "native.jsonl"
        start = time.monotonic_ns()
        result = cli(binary, dict(env, ZORN_NATIVE_TIMINGS=str(timings)), "apply", target, edited,
                     "--base", started["ir_hash"], "--probation-ticks", "3", "--deadline-ms", "60000")
        end = time.monotonic_ns()
        observer.wait(lambda rows: sum(t > end and not (pixel & 0xff) for t, pixel in transitions(rows)) >= 4)
        after = cli(binary, env, "state", target, "--depth", "10")["value"]
        again = subprocess.check_output([helper, env["DISPLAY"], xvfb_pid, "find"], env=env, text=True, timeout=10).strip()
        if xid != again or before["window"] != after["window"] or after["frames"] <= before["frames"] or after["last_error"] != 0:
            raise RuntimeError(f"window or state not retained: {before}, {after}, {xid}, {again}")
        changes = transitions(observer.samples)
        old = {pixel for t, pixel in changes if t < start}
        new = {pixel for t, pixel in changes if t > end}
        if old != {0x00ffff, 0xffffff} or new != {0x00ff00, 0xffff00}:
            raise RuntimeError(f"unexpected original or patched pixel colors: {old}, {new}")
        relevant = [(a, b) for a, b in zip(changes, changes[1:]) if a[0] <= end and b[0] >= start]
        if not relevant:
            raise RuntimeError("no pixel transitions surrounding patch")
        return {"elapsed_ms": (end - start) / 1e6, "native": phases(timings), "xid": xid,
                "bundle_hash": result["bundle_hash"], "before": before, "after": after,
                "observations": len(observer.samples), "transitions": len(changes),
                "max_observed_gap_ms_during_apply": max((b[0] - a[0]) / 1e6 for a, b in relevant),
                "old_rgb": sorted({f'{p:06x}' for t, p in changes if t < start}),
                "new_rgb": sorted({f'{p:06x}' for t, p in changes if t > end})}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, default=ROOT / "compiler/target/release/zorn")
    parser.add_argument("--host", type=Path, default=ROOT / "runtime/build/zorn-host")
    parser.add_argument("--compiler", default="gcc")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="window-proof-") as temporary:
        root = Path(temporary)
        helper = root / "render-x11"
        subprocess.run(["cc", "-std=c17", "-O2", str(ROOT / "tests/e2e/linux-language/render-x11.c"), "-o", helper, "-lX11"], check=True)
        results = {}
        for mode in ("cold", "warm"):
            area = root / mode
            area.mkdir(mode=0o700)
            results[mode] = one(args.binary.resolve(), args.host.resolve(), helper, args.compiler, area, mode == "cold")
        if results["cold"]["bundle_hash"] != results["warm"]["bundle_hash"]:
            raise RuntimeError("cold and warm bundle hashes differ")
        if not results["warm"]["native"]["hits"] or not results["warm"]["native"]["misses"]:
            raise RuntimeError(f"warm patch did not reuse and rebuild native fragments: {results['warm']['native']}")
        print(json.dumps({"tick_ms": 16, "probation_ticks": 3, "results": results,
                          "limits": ["X11 pixel-change observations are sampled approximately every 2 ms, not presentation timestamps; even numbers of missed alternating frames are invisible",
                                     "maximum observed transition gap overlaps the apply interval and includes scheduling, compilation, probation and sampling overhead",
                                     "Xvfb software rendering on this machine does not establish physical display latency"]}, indent=2, sort_keys=True))


if __name__ == "__main__":
    main()
