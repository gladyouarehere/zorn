import json
from pathlib import Path
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import fixtures

with tempfile.TemporaryDirectory(prefix="zorn-text-java-") as temp:
    out = Path(temp)
    subprocess.run(["javac", "-d", str(out), str(HERE / "TextJava.java")], check=True)
    path = out / "input"
    for op, name in enumerate(("validate", "find", "slice", "codepoints", "csv", "log")):
        kind = name if name in ("csv", "log") else "text"
        for variant in ("string", "bytes"):
            data = fixtures.corpus(kind, 8193, True)
            for item in (data, fixtures.malformed(data)):
                path.write_bytes(item)
                result = json.loads(subprocess.check_output(["java", "-XX:-UseTLAB", "-cp", str(out), "TextJava", variant,
                                                             str(path), str(op), "0", "1"], text=True))
                got = result["accepted"], result["checksum"]
                expected = fixtures.oracle(name, item)
                if got != expected:
                    raise ValueError(f"{name} {variant}: expected {expected}, got {got}")
    print("Java text workloads match the oracle")
