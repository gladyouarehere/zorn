#!/usr/bin/env python3
"""Measure end-to-end LSP diagnostic refresh on a generated 5,000-line project."""
import argparse
import json
import os
from pathlib import Path
import statistics
import subprocess
import tempfile
import time


def send(proc, message):
    body = json.dumps(message, separators=(",", ":")).encode()
    proc.stdin.write(b"Content-Length: " + str(len(body)).encode() + b"\r\n\r\n" + body)
    proc.stdin.flush()


def receive(proc):
    header = proc.stdout.readline()
    if not header:
        raise RuntimeError("server exited before the response")
    length = int(header.split(b":", 1)[1])
    if proc.stdout.readline() != b"\r\n":
        raise RuntimeError("bad header terminator")
    body = proc.stdout.read(length)
    if len(body) != length:
        raise RuntimeError("truncated response")
    return json.loads(body)


def refresh(proc, uris):
    diagnostics = {}
    while len(diagnostics) < len(uris):
        message = receive(proc)
        if message.get("method") != "textDocument/publishDiagnostics":
            raise RuntimeError(f"unexpected message: {message}")
        params = message["params"]
        if params["uri"] not in uris or params["uri"] in diagnostics:
            raise RuntimeError(f"unexpected diagnostic URI: {params['uri']}")
        diagnostics[params["uri"]] = params["diagnostics"]
    return diagnostics


def verify(diagnostics, edited, bad):
    errors = [(uri, d["code"]) for uri, found in diagnostics.items()
              for d in found if d["severity"] == 1]
    expected = [(edited, "E_TYPE_MISMATCH")] if bad else []
    if errors != expected:
        codes = {uri: [d["code"] for d in found] for uri, found in diagnostics.items()}
        raise RuntimeError(f"unexpected compiler diagnostics: {codes}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("server", type=Path, help="path to the release zorn-lsp executable")
    parser.add_argument("--samples", type=int, default=20)
    parser.add_argument("--warmup", type=int, default=3)
    args = parser.parse_args()
    if args.samples < 1 or args.warmup < 0:
        parser.error("samples must be positive and warmup nonnegative")
    server = args.server.resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix="zorn-lsp-bench-") as temp:
        root = Path(temp)
        files = []
        for part in range(5):
            lines = []
            for i in range(part * 333, (part + 1) * 333):
                lines += [f"fn bench_fn_{i}(value: u32) -> u32 {{", "    return value + 1u32;", "}"]
            if part == 4:
                lines += ["struct State { value: u32 }", "cell app { state: State; }",
                          "fn app.init() -> State { return State { value: 0u32 }; }",
                          "fn app.step(inout state: State, _dt: f64) -> void { state.value = bench_fn_0(state.value); }",
                          "// benchmark"]
            file = root / f"part{part}.zorn"
            file.write_text("\n".join(lines) + "\n")
            files.append(file)
        assert sum(len(f.read_text().splitlines()) for f in files) == 5000
        project = root / "app.zornproj"
        project.write_text(json.dumps({"format": "zorn.project/v1", "sources": [f.name for f in files]}))
        uris = {f.as_uri() for f in files}
        edited = files[-1].as_uri()
        original = files[-1].read_text()
        invalid = original.replace("bench_fn_0(state.value)", "true")
        proc = subprocess.Popen([str(server), "--project", str(project)], stdin=subprocess.PIPE, stdout=subprocess.PIPE)
        try:
            send(proc, {"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"capabilities": {}}})
            if receive(proc).get("id") != 1:
                raise RuntimeError("initialization failed")
            send(proc, {"jsonrpc": "2.0", "method": "initialized", "params": {}})
            verify(refresh(proc, uris), edited, False)
            send(proc, {"jsonrpc": "2.0", "method": "textDocument/didOpen", "params": {
                "textDocument": {"uri": edited, "languageId": "zorn", "version": 1, "text": original}}})
            verify(refresh(proc, uris), edited, False)
            elapsed = []
            for sample in range(args.warmup + args.samples):
                bad = sample % 2 == 0
                start = time.perf_counter_ns()
                send(proc, {"jsonrpc": "2.0", "method": "textDocument/didChange", "params": {
                    "textDocument": {"uri": edited, "version": sample + 2},
                    "contentChanges": [{"text": invalid if bad else original}]}})
                diagnostics = refresh(proc, uris)
                elapsed_ms = (time.perf_counter_ns() - start) / 1e6
                verify(diagnostics, edited, bad)
                if sample >= args.warmup:
                    elapsed.append(elapsed_ms)
            send(proc, {"jsonrpc": "2.0", "id": 2, "method": "shutdown", "params": {}})
            if receive(proc).get("id") != 2:
                raise RuntimeError("shutdown failed")
            send(proc, {"jsonrpc": "2.0", "method": "exit", "params": {}})
            if proc.wait(timeout=10) != 0:
                raise RuntimeError("server exited unsuccessfully")
        finally:
            if proc.poll() is None:
                proc.kill()
                proc.wait()
        ordered = sorted(elapsed)
        p95 = ordered[max(0, (95 * len(ordered) + 99) // 100 - 1)]
        print(json.dumps({"lines": 5000, "files": 5, "functions": 1665,
                          "samples": len(elapsed), "warmup": args.warmup,
                          "load_1m": round(os.getloadavg()[0], 2),
                          "p50_ms": round(statistics.median(elapsed), 2),
                          "p95_ms": round(p95, 2), "min_ms": round(min(elapsed), 2),
                          "max_ms": round(max(elapsed), 2)}, sort_keys=True))


if __name__ == "__main__":
    main()
