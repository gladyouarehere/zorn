#!/bin/sh
. "$E2E_LIB/common.sh"
e2e_init
e2e_start "$E2E_LIB/../../../examples/live_sim/sim.zorn" --paused --grant log
zr exec "$E2E_ID" 'for i in 2u32..100000 { let h = arena_alloc(inout state.particles, particle(cast<f32>(i), 0.0f32)); }' --deadline-ms 10000
assert_exit 0

"$ZORN" --json state "$E2E_ID" >"$E2E_TMP/root.json" || e2e_fail 'reading root state'
python3 - "$E2E_TMP/root.json" <<'PY' || e2e_fail 'default state is unbounded or has the wrong prefix'
import json, os, sys
assert os.path.getsize(sys.argv[1]) < 65536
with open(sys.argv[1]) as f:
    r = json.load(f)['result']
particles = r['value']['particles']
assert r['truncated'] and particles['len'] == 100000
assert [p['handle']['index'] for p in particles['items']] == list(range(64))
PY
zr state "$E2E_ID" --path particles --offset 99997 --limit 2; assert_exit 0
assert_field "$ZORN_OUT" result.total 100000
assert_field "$ZORN_OUT" result.truncated true
printf '%s' "$ZORN_OUT" | python3 -c '
import json, sys
items = json.load(sys.stdin)["result"]["value"]["items"]
assert [(p["handle"]["index"], p["value"]["position"]) for p in items] == [(99997, 99997), (99998, 99998)]
' || e2e_fail 'wrong page at end of arena'
zr state "$E2E_ID" --path 'particles[99999].position'; assert_exit 0
assert_field "$ZORN_OUT" result.truncated false
printf '%s' "$ZORN_OUT" | python3 -c 'import json, sys; assert json.load(sys.stdin)["result"]["value"] == 99999' || e2e_fail 'wrong final particle'
e2e_stop "$E2E_ID"
e2e_assert_clean
