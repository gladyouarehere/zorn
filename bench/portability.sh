#!/bin/sh
# Run inside the native benchmark container with a pinned CPU.
set -eu
[ "$#" = 3 ] || { echo "usage: portability.sh OUTPUT_DIRECTORY COHORT RUN_ID" >&2; exit 2; }
: "${BENCH_CPU:?pin timing with bench/docker/run.sh --portable --cpu N}"
: "${BENCH_FIXTURE_CODEGEN:?build the benchmark fixture emitter in the portable container}"
out=$1
cohort=$2
run_id=$3
mkdir -p "$out"
export BENCH_BUILD
BENCH_BUILD=$(mktemp -d)
trap 'rm -rf "$BENCH_BUILD"' EXIT
trap 'exit 130' INT TERM
export GIT_OPTIONAL_LOCKS=0
revision=$(git rev-parse HEAD)
# Capture the pinned core's identity and version the actual package inventory.
python3 -IB - "$cohort" > "$out/environment.json" <<'PY'
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys

cpu = os.environ["BENCH_CPU"]
fields = {}
for block in Path("/proc/cpuinfo").read_text().split("\n\n"):
    entry = dict(tuple(part.strip() for part in line.split(":", 1))
                 for line in block.splitlines() if ":" in line)
    if entry.get("processor") == cpu:
        fields = entry
        break
model = {k: fields[k] for k in ("vendor_id", "model name", "cpu family", "model", "stepping",
                                "microcode", "CPU implementer", "CPU architecture",
                                "CPU variant", "CPU part", "CPU revision") if k in fields}
inventory = subprocess.check_output(["dpkg-query", "-W", "-f", "${Package}=${Version}\n"])
toolchain = hashlib.sha256(Path("bench/docker/Dockerfile").read_bytes() + inventory).hexdigest()
print(json.dumps({"arch": os.uname().machine, "cohort": sys.argv[1], "cpu_model": model,
                  "cpu": int(cpu), "kernel": os.uname().release, "toolchain": toolchain,
                  "worktree_dirty": bool(subprocess.check_output(
                      ["git", "status", "--porcelain", "--untracked-files=no"]))}))
PY
# Exercise the runtime readiness syscall on this kernel before collecting timings.
gcc -std=c17 -O2 -Wall -Wextra -Wpedantic -Werror -I runtime/include \
    runtime/tests/test_poll.c runtime/src/resource.c -o "$BENCH_BUILD/test-poll"
"$BENCH_BUILD/test-poll"

# A separate instrumented pass exercises the same C projection and its runtime
# helpers under UBSan. Exclude these timings from the measured captures.
UBSAN_OPTIONS=halt_on_error=1:print_stacktrace=1 \
    python3 -IB bench/steady/steady.py --quick --ubsan > "$out/ubsan.json"

# Collect one observation per suite from each fresh invocation.
rounds=${BENCH_HISTORY_RUNS:-8}
case $rounds in *[!0-9]*|'') exit 2 ;; esac
[ "$rounds" -gt 0 ] || exit 2
i=1
while [ "$i" -le "$rounds" ]; do
    python3 -IB bench/steady/steady.py --quick > "$out/steady-$i.json"
    python3 -IB bench/cross-language/run.py "$AWFY_CHECKOUT" --cpu "$BENCH_CPU" \
        --java-warmup 200 --java-samples 30 --script-warmup 200 --script-samples 30 \
        --dynamic-warmup 20 --dynamic-samples 15 > "$out/awfy-$i.json"
    python3 -IB bench/history.py capture steady "$out/steady-$i.json" --revision "$revision" \
        --run-id "$run_id.$i" --environment "$out/environment.json" --output "$out/capture-steady-$i.json"
    python3 -IB bench/history.py capture cross-language "$out/awfy-$i.json" --revision "$revision" \
        --run-id "$run_id.$i" --environment "$out/environment.json" --output "$out/capture-awfy-$i.json"
    i=$((i + 1))
done
