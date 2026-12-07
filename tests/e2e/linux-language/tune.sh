#!/bin/sh
# Compare the fixed application workloads against the current protocol's reference.
# Run from the repository root: sh tests/e2e/linux-language/tune.sh [--reference-machine]
#
# Always (portable, part of tests/e2e/linux-language/run.sh and `make test`): runs perf.sh, which
# checks the application output, requires the dataset and budgets to equal the published
# reference, and fails for a missed budget. Whether this machine equals the recorded reference
# machine (bench/LINUX-APPLICATIONS.md) is reported as information and never skips or fails.
#
# --reference-machine (opt-in, strict before/after regression comparison): additionally requires
# every recorded machine condition (kernel, CPU, affinity, cc, rustc, Python, build) to equal the
# reference, and fails otherwise, because the before/after distributions are comparable only there.
set -eu
strict=0
case ${1-} in
    '') ;;
    --reference-machine) strict=1 ;;
    *) echo "usage: sh tests/e2e/linux-language/tune.sh [--reference-machine]" >&2; exit 2 ;;
esac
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
python3 -IB - "$root/bench/linux-application-reference.json" "$result" "$strict" <<'PY'
import json
import sys

with open(sys.argv[1]) as f:
    before = json.load(f)
with open(sys.argv[2]) as f:
    after = json.load(f)
strict = sys.argv[3] == "1"

if before["dataset"] != after["dataset"] or before["budgets"] != after["budgets"]:
    raise SystemExit("reference is not comparable: dataset and budgets must match")
conditions = ("system", "cpu_model", "cpu", "original_affinity", "cc", "rustc", "python", "build")
differs = [key for key in conditions if before["machine"].get(key) != after["machine"].get(key)]
print(json.dumps({"before": before, "after": after, "reference_machine": not differs,
                  "differs_from_reference": differs}, sort_keys=True))
if differs:
    note = (f"tune: machine differs from the reference in {', '.join(differs)}; "
            "the before/after comparison is informational only")
    print(note, file=sys.stderr)
missed = [key for key, passed in after["within_budget"].items() if not passed]
if missed:
    raise SystemExit(f"release budgets missed: {', '.join(missed)}")
if strict and differs:
    raise SystemExit(f"--reference-machine: tune comparison requires the reference machine; "
                     f"differs in {', '.join(differs)}")
print(f"tune: all {len(after['within_budget'])} budgets met", file=sys.stderr)
PY
