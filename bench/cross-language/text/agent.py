"""Build and exercise the agentlang cell inside the benchmark container."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]
SOURCES = ("guard", "domain", "arena", "bytes", "reflect", "json", "platform", "resource", "host")
sys.path.insert(0, str(HERE))


def build(out, cli):
    host = out / "text-host"
    command = ["gcc", "-std=c17", "-O2", "-Wall", "-Wextra", "-Wpedantic", "-Werror",
               "-I", str(ROOT / "runtime/include"), "-I", str(ROOT / "bench/ref"),
               str(HERE / "agent_host.c"),
               *(str(ROOT / "runtime/src" / (name + ".c")) for name in SOURCES),
               str(ROOT / "providers/event/event.c"), "-o", str(host), "-pthread", "-ldl", "-lm"]
    subprocess.run(command, check=True)
    bundle = out / "text.albundle"
    env = {**os.environ, "CC": "gcc"}
    subprocess.run([str(cli), "--json", "build", str(HERE / "workload.al"), "-o", str(bundle)],
                   check=True, stdout=subprocess.PIPE, text=True, env=env)
    manifest = json.loads((bundle / "manifest.json").read_text())
    return host, bundle / manifest["binary"]


def sample(host, binary, path, operation, warmup=0, samples=1):
    process = subprocess.run([str(host), str(binary), str(path), str(operation), str(warmup), str(samples)],
                             check=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
    result = json.loads(process.stdout)
    if (len(result["ns_per_step"]) != samples or len(result["domain_growths"]) != samples or
            any(n <= 0 for n in result["ns_per_step"]) or any(n < 0 for n in result["domain_growths"])):
        raise ValueError("bad agentlang sample")
    return result


def smoke(cli):
    import fixtures
    operations = ("validate", "find", "slice", "codepoints", "csv", "log")
    with tempfile.TemporaryDirectory(prefix="al-text-smoke-") as temp:
        out = Path(temp)
        host, binary = build(out, cli)
        path = out / "input"
        for op, name in enumerate(operations):
            kind = name if name in ("csv", "log") else "text"
            for multilingual in (False, True):
                valid = fixtures.corpus(kind, 8193, multilingual)
                for data in (valid, fixtures.malformed(valid)):
                    path.write_bytes(data)
                    expected = fixtures.oracle(name, data)
                    result = sample(host, binary, path, op, warmup=1, samples=2)
                    actual = result["accepted"], result["checksum"]
                    if actual != expected:
                        raise ValueError(f"{name} multilingual={multilingual}: expected {expected}, got {actual}")
        for op, inputs in ((4, (b'a,b,c"d,e\r\n', b'a,b,c\n')),
                           (5, (b'999.0.0.1 - u [t] "GET / HTTP/1.1" 200 1\n', b'bad\n'))):
            for data in inputs:
                path.write_bytes(data)
                result = sample(host, binary, path, op)
                if (result["accepted"], result["checksum"]) != (False, 0):
                    raise ValueError(f"invalid syntax accepted: {data!r}")


if __name__ == "__main__":
    smoke(Path(os.environ["AGENTLANG"]))
    print("agentlang text workload: oracle checks passed")
