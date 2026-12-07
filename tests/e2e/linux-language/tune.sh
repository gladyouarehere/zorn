#!/bin/sh
# Compare the fixed application workloads against the current protocol's reference.
# Run from the repository root: sh tests/e2e/linux-language/tune.sh
# The comparison is meaningful only on the recorded reference machine (bench/LINUX-APPLICATIONS.md):
# elsewhere it skips (exit 77, as tests/e2e/linux-language/run.sh expects), like a missing display.
set -eu
root=$(cd "$(dirname "$0")/../../.." && pwd)
result=$(mktemp)
trap 'rm -f "$result"' EXIT HUP INT TERM
# This comparison requires the reference's release builds, even when the enclosing
# E2E run supplies a debug or sanitized toolchain. perf.sh itself honors overrides;
# its separate E2E invocation exercises that supplied toolchain.
(
    unset AGENTLANG AGENTLANG_HOST AGENTLANG_E2E_SANITIZE AGENTLANG_PROCESS_BROKER
    sh "$root/tests/e2e/linux-language/perf.sh"
) > "$result"
python3 - "$root/bench/linux-application-reference.json" "$result" <<'PY'
import json
import sys

with open(sys.argv[1]) as f:
    before = json.load(f)
with open(sys.argv[2]) as f:
    after = json.load(f)

conditions = ("system", "cpu_model", "cpu", "original_affinity", "cc", "rustc", "python", "build")
mismatch = [key for key in conditions if before["machine"][key] != after["machine"][key]]
if mismatch:
    print(f"skipped: tune comparison requires the reference machine; differs in {', '.join(mismatch)}",
          file=sys.stderr)
    raise SystemExit(77)
if before["dataset"] != after["dataset"] or before["budgets"] != after["budgets"]:
    raise SystemExit("reference is not comparable: dataset and budgets must match")
print(json.dumps({"before": before, "after": after}, sort_keys=True))
missed = [key for key, passed in after["within_budget"].items() if not passed]
if missed:
    raise SystemExit(f"release budgets missed: {', '.join(missed)}")
PY
