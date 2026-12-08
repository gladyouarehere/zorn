#!/bin/sh
# Text-key maps and sets: collisions, growth, equality, removal and durable order.
: "${E2E_LIB:=$(cd "$(dirname "$0")/../lib" && pwd)}"
. "$E2E_LIB/common.sh"
e2e_init
root=$(cd "$E2E_LIB/../../.." && pwd)
program=$root/tests/conformance/maps/counter.zornproj
store=$E2E_TMP/store

zr check "$program"
assert_exit 0
e2e_start "$program" --paused --store "$store"
zr tick census 1
assert_exit 0
zr call census equal
assert_exit 0
assert_field "$ZORN_OUT" result.value true
zr call census valid
assert_exit 0
assert_field "$ZORN_OUT" result.value true

save_counts() {
    zr state census --path counts --limit 128
    assert_exit 0
    printf '%s' "$ZORN_OUT" | python3 -c '
import json, sys
value = json.load(sys.stdin)["result"]["value"]
words = "a q a café q café b c d e f g h i j k l m n o p r s t u".split() + ["", "\0"]
expected = {}
for word in words:
    expected[word] = expected.get(word, 0) + 1
index = list(expected).index("q")
expected = list(expected.items())
if sys.argv[2] == "reinserted":
    removed = expected[index]
    expected[index] = expected.pop()
    expected.append(removed)
entries = [(e["key"]["text"], e["value"]) for e in value["entries"]]
assert entries == expected, entries
assert len(value["buckets"]) == 64, value["buckets"]
with open(sys.argv[1], "w", encoding="utf-8") as out:
    json.dump(value, out, ensure_ascii=False, sort_keys=True)
' "$1" "$2" || e2e_fail 'map contents or iteration order differ'
}

save_names() {
    zr state census --path names --limit 128
    assert_exit 0
    printf '%s' "$ZORN_OUT" | python3 -c '
import json, sys
value = json.load(sys.stdin)["result"]["value"]
words = "a q a café q café b c d e f g h i j k l m n o p r s t u".split() + ["", "\0"]
expected = list(dict.fromkeys(words))
if sys.argv[2] == "reinserted":
    index = expected.index("q")
    expected[index] = expected.pop()
    expected.append("q")
entries = [e["key"]["text"] for e in value["storage"]["entries"]]
assert entries == expected, entries
with open(sys.argv[1], "w", encoding="utf-8") as out:
    json.dump(value, out, ensure_ascii=False, sort_keys=True)
' "$1" "$2" || e2e_fail 'set contents or iteration order differ'
}

save_text_values() {
    zr state census --path texts --limit 128
    assert_exit 0
    printf '%s' "$ZORN_OUT" | python3 -c '
import json, sys
value = json.load(sys.stdin)["result"]["value"]
entries = {e["key"]["text"]: e["value"]["text"] for e in value["entries"]}
assert entries["a"] == "changed", entries
assert all(v == k for k, v in entries.items() if k != "a"), entries
with open(sys.argv[1], "w", encoding="utf-8") as out:
    json.dump(value, out, ensure_ascii=False, sort_keys=True)
' "$1" || e2e_fail 'owned map values differ'
}

save_counts "$E2E_TMP/before.json" initial
save_names "$E2E_TMP/names-before.json" initial
save_text_values "$E2E_TMP/texts-before.json"
zr checkpoint census
assert_exit 0
e2e_stop census
e2e_start census --store "$store" --restore --paused
save_counts "$E2E_TMP/restored.json" initial
cmp "$E2E_TMP/before.json" "$E2E_TMP/restored.json" || e2e_fail 'checkpoint changed the map'
save_names "$E2E_TMP/names-restored.json" initial
cmp "$E2E_TMP/names-before.json" "$E2E_TMP/names-restored.json" || e2e_fail 'checkpoint changed the set'
save_text_values "$E2E_TMP/texts-restored.json"
cmp "$E2E_TMP/texts-before.json" "$E2E_TMP/texts-restored.json" || e2e_fail 'checkpoint changed owned values'
zr call census equal
assert_exit 0
assert_field "$ZORN_OUT" result.value true
zr call census membership
assert_exit 0
assert_field "$ZORN_OUT" result.value true

zr call census set_a 99
assert_exit 0
zr call census equal_keys
assert_exit 0
assert_field "$ZORN_OUT" result.value true
zr call census equal
assert_exit 0
assert_field "$ZORN_OUT" result.value false
zr call census set_a 2
assert_exit 0

zr call census remove_q
assert_exit 0
assert_field "$ZORN_OUT" result.value true
zr call census equal
assert_exit 0
assert_field "$ZORN_OUT" result.value false
zr call census valid
assert_exit 0
assert_field "$ZORN_OUT" result.value true
zr call census add_other
assert_exit 0
assert_field "$ZORN_OUT" result.value true
zr call census equal_keys
assert_exit 0
assert_field "$ZORN_OUT" result.value false
zr call census equal_names
assert_exit 0
assert_field "$ZORN_OUT" result.value false
zr call census remove_other
assert_exit 0
assert_field "$ZORN_OUT" result.value true
zr call census reinsert_q
assert_exit 0
assert_field "$ZORN_OUT" result.value true
zr call census equal
assert_exit 0
assert_field "$ZORN_OUT" result.value true
save_counts "$E2E_TMP/reinserted.json" reinserted
save_names "$E2E_TMP/names-reinserted.json" reinserted
zr checkpoint census
assert_exit 0
e2e_stop census
e2e_start census --store "$store" --restore --paused
save_counts "$E2E_TMP/reinserted-restored.json" reinserted
cmp "$E2E_TMP/reinserted.json" "$E2E_TMP/reinserted-restored.json" || e2e_fail 'checkpoint changed the reinserted map'
save_names "$E2E_TMP/names-reinserted-restored.json" reinserted
cmp "$E2E_TMP/names-reinserted.json" "$E2E_TMP/names-reinserted-restored.json" || e2e_fail 'checkpoint changed the reinserted set'
zr call census equal
assert_exit 0
assert_field "$ZORN_OUT" result.value true
zr call census membership
assert_exit 0
assert_field "$ZORN_OUT" result.value true
e2e_stop census

# A failed growth in a live step must not leave the index detached from its entries.
e2e_start "$program" --paused --mem-limit 50000
zr tick census 1
assert_exit 0
zr tick census 1
assert_exit 4
assert_field "$ZORN_OUT" error.details.fault.trap TRAP_OOM
zr call census valid
assert_exit 0
assert_field "$ZORN_OUT" result.value true
e2e_stop census

# Measure the live host's CPU time so CLI startup and scheduler delays do
# not dominate the scaling check. Alternate sizes and take the median.
e2e_start "$program" --paused
python3 - "$ZORN" "$E2E_PID" <<'PY' || e2e_fail 'map churn or scaling check failed'
import ctypes
import json
import os
import statistics
import subprocess
import sys
import time

clock = ctypes.c_int()
error = ctypes.CDLL(None).clock_getcpuclockid(int(sys.argv[2]), ctypes.byref(clock))
if error:
    raise OSError(error, os.strerror(error))
samples = {12000: [], 24000: []}
for _ in range(3):
    for count, times in samples.items():
        before = time.clock_gettime_ns(clock.value)
        reply = subprocess.run(
            [sys.argv[1], "--json", "call", "census", "churn", str(count), "--deadline-ms", "5000"],
            check=False, capture_output=True, text=True,
        )
        times.append(time.clock_gettime_ns(clock.value) - before)
        assert reply.returncode == 0, (reply.stdout, reply.stderr)
        assert json.loads(reply.stdout)["result"]["value"] is True, reply.stdout
small, large = (statistics.median(times) for times in samples.values())
print(f"Map churn host CPU time: 12,000 cycles {small / 1e6:.2f} ms, "
      f"24,000 cycles {large / 1e6:.2f} ms ({large / small:.2f}x)")
assert large <= 3 * small, "doubling the workload took more than three times the CPU time"
PY
e2e_stop census
e2e_assert_clean
printf '%s\n' 'PASS maps: text keys, wrapped collisions, growth, deletion, churn, restart and OOM'
