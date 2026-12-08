#!/bin/sh
. "$E2E_LIB/common.sh"
e2e_init
counter=$E2E_LIB/../../../examples/counter
out=$E2E_TMP/counter.zornbundle
zr build "$counter/counter.zorn" -o "$out"; assert_exit 0
binary=$(json_field "$ZORN_OUT" result.binary)
e2e_start "$out" --paused
target=$E2E_ID socket=$E2E_SOCKET

# The CLI deliberately hides its patch scratch directory. A second host's store
# supplies the *real* verified patch images for replay from one reusable path.
store=$E2E_TMP/store
e2e_start "$out" --paused --store "$store"
candidate() {
    e2e_template "$1" "$E2E_TMP/p.zorn" "$E2E_ID"
    zr patch "$E2E_ID" "$E2E_TMP/p.zorn" --probation-ticks 0; assert_exit 0
    ir=$(json_field "$ZORN_OUT" result.ir_hash)
    base=$(json_field "$ZORN_OUT" result.base_ir_hash)
    zr history "$E2E_ID"; assert_exit 0
    artifact=$(json_field "$ZORN_OUT" "result.entries.$2.artifact_id") || e2e_fail 'no committed artifact'
    cp "$store/artifacts/$artifact/cell.so" "$binary" || e2e_fail 'overwriting the client bundle'
}
submit() {
    python3 - "$socket" "$binary" "$base" "$ir" "$1" <<'PY' || e2e_fail 'same-path submit failed'
import json, socket, sys
sock, image, base, ir, generation = sys.argv[1:]
request = dict(v=1, id='load', method='patch', params=dict(so_path=image, base_ir_hash=base, ir_hash=ir, probation_ticks=0))
with socket.socket(socket.AF_UNIX) as s:
    s.settimeout(10)
    s.connect(sock)
    s.sendall(json.dumps(request).encode() + b'\n')
    with s.makefile('rb') as reply:
        msg = json.loads(reply.readline())
    assert msg['ok'] and msg['result']['new_gen'] == int(generation), msg
PY
}
tick_count() {
    zr tick "$target" 1; assert_exit 0
    zr state "$target" --path count; assert_exit 0
    assert_field "$ZORN_OUT" result.value "$1"
}
candidate "$counter/patch_code_only.zorn" 1
tick_count 42  # overwritten on disk, still running the original +1
submit 2
tick_count 44
sed 's/s.count + 2/s.count + 7/' "$counter/patch_code_only.zorn" >"$E2E_TMP/seven.zorn"
candidate "$E2E_TMP/seven.zorn" 2
tick_count 46  # still +2 until the next submit, despite the identical filename
submit 3
tick_count 53
e2e_stop "$E2E_ID"
e2e_stop "$target"
e2e_assert_clean
