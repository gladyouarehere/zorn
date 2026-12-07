"""Compile available text implementations and compare them with the oracle."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import fixtures
import agent


def build(out):
    agent_host, binary = agent.build(out, Path(os.environ["AGENTLANG"]))
    commands = {"agentlang": [agent_host, binary]}
    for name, tool, flags, source in (
        ("C++", "g++", ["-std=c++17", "-O2", "-Wall", "-Wextra", "-Wpedantic", "-Werror"], "text.cpp"),
        ("Rust", "rustc", ["--edition=2024", "-C", "opt-level=2"], "text.rs"),
        ("Go", "go", ["build"], "text.go"),
    ):
        exe = out / (name.lower().replace('+', 'p'))
        subprocess.run([tool, *flags, "-o", str(exe), str(HERE / source)], check=True)
        commands[name] = [exe]
    zig_lib = out / "libtextzig.a"
    subprocess.run(["zig", "build-lib", "-target", "native", "-mcpu", "baseline", "-fPIC", "-fcompiler-rt",
                    "-O", "ReleaseSafe", "-lc", "--cache-dir", str(out / "zig-cache"),
                    f"-femit-bin={zig_lib}", str(HERE / "text.zig")], check=True)
    zig_host = out / "zig-text"
    subprocess.run(["gcc", "-std=c17", "-O2", "-Wall", "-Wextra", "-Wpedantic", "-Werror",
                    str(HERE / "zig_host.c"), str(zig_lib), "-o", str(zig_host), "-ldl", "-lpthread", "-lm"], check=True)
    commands["Zig"] = [zig_host]
    includes = subprocess.check_output(["python3-config", "--includes"], text=True).split()
    counter = out / "python_alloc.so"
    subprocess.run(["gcc", "-std=c17", "-O2", "-Wall", "-Wextra", "-Wpedantic", "-Werror", "-shared", "-fPIC",
                    *includes, str(HERE / "python_alloc.c"), "-o", str(counter)], check=True)
    os.environ["TEXT_PY_COUNTER"] = str(counter)
    commands["Python"] = [sys.executable, "-IB", HERE / "text.py"]
    commands["Node.js"] = ["node", HERE / "text.js"]
    classes = out / "java"
    classes.mkdir()
    subprocess.run(["javac", "-d", str(classes), str(HERE / "TextJava.java")], check=True)
    commands["Java String"] = ["java", "-cp", classes, "TextJava", "string"]
    commands["Java bytes"] = ["java", "-cp", classes, "TextJava", "bytes"]
    return commands


def run():
    operations = ("validate", "find", "slice", "codepoints", "csv", "log")
    with tempfile.TemporaryDirectory(prefix="al-text-smoke-") as temp:
        out = Path(temp)
        commands = build(out)
        path = out / "input"
        for op, name in enumerate(operations):
            kind = name if name in ("csv", "log") else "text"
            for multilingual in (False, True):
                valid = fixtures.corpus(kind, 8193, multilingual)
                for data in (valid, fixtures.malformed(valid)):
                    path.write_bytes(data)
                    expected = fixtures.oracle(name, data)
                    for label, command in commands.items():
                        profiled_command = ([command[0], "-XX:-UseTLAB", *command[1:]]
                                            if label.startswith("Java ") else command)
                        process = subprocess.run([*(str(x) for x in profiled_command), str(path), str(op), "1", "2"],
                                                 stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, check=True)
                        result = json.loads(process.stdout)
                        actual = result["accepted"], result["checksum"]
                        if actual != expected:
                            raise ValueError(f"{label}: {name} multilingual={multilingual}: expected {expected}, got {actual}")
                        counts = result.get("allocation_calls", result.get("domain_growths", result.get("python_allocator_calls", result.get("allocation_samples"))))
                        if len(counts) != 2 or len(result["ns_per_step"]) != 2 or min(result["ns_per_step"]) <= 0:
                            raise ValueError(f"{label}: invalid samples: {result}")
        print("text workload oracle checks passed: " + ", ".join(commands))


if __name__ == "__main__":
    run()
