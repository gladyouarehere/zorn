#!/bin/sh
# Owned callable values and symbolic dispatch. Run: sh tests/e2e/linux-language/functions.sh
: "${E2E_LIB:=$(cd "$(dirname "$0")/../lib" && pwd)}"
. "$E2E_LIB/common.sh"
e2e_init

prog=$E2E_TMP/mapper.zorn
store=$E2E_TMP/store
cat >"$prog" <<'ZORN'
enum Targets {
    Add,
    Sub,
}

struct Transform {
    target: Targets,
    capture: Bytes,
}

struct Mapping {
    transform: Transform,
    inputs: [i64; 3],
    outputs: [i64; 3],
}

cell mapper {
    state: Mapping;
    caps: [];
}

fn make_transform(target: Targets, move data: Bytes) -> Transform {
    return Transform { target: target, capture: move data };
}

fn add(in cb: Transform, x: i64) -> i64 {
    return x + cast<i64>(bytes_get(in cb.capture, 0));
}

fn sub(in cb: Transform, x: i64) -> i64 {
    return x - cast<i64>(bytes_get(in cb.capture, 0));
}

fn apply(in cb: Transform, x: i64) -> i64 dispatch cb.target {
    Targets::Add => add,
    Targets::Sub => sub,
}

fn mapper.init() -> Mapping {
    let mut capture = bytes_new();
    bytes_push(inout capture, 7);
    return Mapping {
        transform: make_transform(Targets::Add, move capture),
        inputs: [0, 10, -5],
        outputs: [0; 3],
    };
}

fn mapper.step(inout s: Mapping, _dt: f64) -> void {
    for i in 0usize..s.inputs.len {
        s.outputs[i] = apply(in s.transform, s.inputs[i]);
    }
}
ZORN

start_mapper() {
    # The checkpoint and live checks are required; do not skip on an unsupported host.
    zr run "$@" --store "$store" --paused --detach
    assert_exit 0
    E2E_ID=$(json_field "$ZORN_OUT" result.id) || e2e_fail "run did not return an id: $ZORN_OUT"
}

state_value() {
    zr state "$E2E_ID"
    assert_exit 0
    json_field "$ZORN_OUT" result.value || e2e_fail "state did not return a value: $ZORN_OUT"
}

assert_mapping() {
    zr tick "$E2E_ID" 1
    assert_exit 0
    value=$(state_value) || exit 1
    assert_field "$value" transform.target "$1"
    assert_field "$value" transform.capture.len 1
    assert_field "$value" transform.capture.hex 07
    assert_field "$value" inputs '[0, 10, -5]'
    assert_field "$value" outputs "$2"
}

apply_patch() {
    {
        printf 'patch mapper base #{{ir_hash}} {\n'
        cat
        printf '}\n'
    } >"$E2E_TMP/patch.tmpl.zorn"
    e2e_template "$E2E_TMP/patch.tmpl.zorn" "$E2E_TMP/patch.zorn" "$E2E_ID"
    zr patch "$E2E_ID" "$E2E_TMP/patch.zorn" --probation-ticks 0
}

assert_rejected() {
    assert_exit 1
    assert_field "$ZORN_OUT" error.code "$1"
    assert_field "$ZORN_OUT" "diagnostics.0.details.$2" "$3"
    [ "$(state_value)" = "$before" ] || e2e_fail "$1 changed state"
    zr inspect "$E2E_ID" --brief
    assert_exit 0
    assert_field "$ZORN_OUT" result.generation "$base_gen"
    assert_field "$ZORN_OUT" result.ir_hash "$base_hash"
}

start_mapper "$prog"
assert_mapping Add '[7, 17, 2]'
zr exec "$E2E_ID" 'state.transform.target = Targets::Sub;'
assert_exit 0
assert_mapping Sub '[-7, 3, -12]'
printf '%s\n' '{"case":"map","Add":[7,17,2],"Sub":[-7,3,-12],"capture_hex":"07"}'

zr inspect "$E2E_ID" --brief
assert_exit 0
base_gen=$(json_field "$ZORN_OUT" result.generation) || e2e_fail "inspect did not return a generation"
base_hash=$(json_field "$ZORN_OUT" result.ir_hash) || e2e_fail "inspect did not return an IR hash"
canon=$E2E_TMP/canonical.zorn
"$ZORN" source "$E2E_ID" >"$canon" || e2e_fail "cannot read canonical source"
for lowered in 'match cb.target {' 'return add(in cb, x);' 'return sub(in cb, x);'; do
    grep -Fq "$lowered" "$canon" || e2e_fail "canonical dispatch missing: $lowered"
done
zr check "$canon"
assert_exit 0
assert_field "$ZORN_OUT" result.ir_hash "$base_hash"
printf '%s\n' '{"case":"canonical","match":true,"stable_ir_hash":true}'

before=$(state_value) || exit 1
apply_patch <<'ZORN'
    fn escape(in data: Bytes) -> Transform {
        return Transform { target: Targets::Add, capture: move data };
    }
ZORN
assert_rejected E_PARTIAL_MOVE place data

apply_patch <<'ZORN'
    fn sub(inout cb: Transform, x: i64) -> i64 {
        return x - cast<i64>(bytes_get(in cb.capture, 0));
    }
ZORN
assert_rejected E_ARG_MODE_MISMATCH function sub

apply_patch <<'ZORN'
    fn sub(in cb: Transform, x: i64) caps [stdout] -> i64 {
        println("unexpected capability");
        return x - cast<i64>(bytes_get(in cb.capture, 0));
    }
ZORN
assert_rejected E_CAP_MISSING caller apply

apply_patch <<'ZORN'
    struct Transform {
        target: Targets,
        capture: Bytes,
        bias: i64,
    }

    fn make_transform(target: Targets, move data: Bytes) -> Transform {
        return Transform { target: target, capture: move data, bias: 0 };
    }
ZORN
assert_rejected E_MIGRATE_UNDERIVABLE causes.0.added_fields '["bias"]'
printf '%s\n' '{"case":"rejects","borrow":"E_PARTIAL_MOVE","signature":"E_ARG_MODE_MISMATCH","capability":"E_CAP_MISSING","capture_layout":"E_MIGRATE_UNDERIVABLE","state_unchanged":true}'

apply_patch <<'ZORN'
    fn sub(in cb: Transform, x: i64) -> i64 {
        return x - 2 * cast<i64>(bytes_get(in cb.capture, 0));
    }
ZORN
assert_exit 0
assert_field "$ZORN_OUT" result.old_gen "$base_gen"
assert_field "$ZORN_OUT" result.migrated false
new_gen=$(json_field "$ZORN_OUT" result.new_gen) || e2e_fail "patch did not return a generation"
[ "$(state_value)" = "$before" ] || e2e_fail "body redefinition changed stored state"
assert_mapping Sub '[-14, -4, -19]'
printf '%s\n' '{"case":"redefine","target":"Sub","outputs":[-14,-4,-19],"migrated":false}'

saved=$(state_value) || exit 1
zr checkpoint "$E2E_ID"
assert_exit 0
checkpoint=$(json_field "$ZORN_OUT" result.path) || e2e_fail "checkpoint did not return a path"
# Exact root encoding: enum tag, byte-buffer length/data, then the two i64 arrays.
python3 - "$checkpoint" <<'PY' || e2e_fail "checkpoint did not encode just the symbolic target and state values"
import struct
import sys

with open(sys.argv[1], "rb") as file:
    data = file.read()
assert data[:8] == b"ZRSTATE1"
(target_len,) = struct.unpack_from("<H", data, 8)
pos = 10 + target_len + 3 * 8 + 2 * 64
(payload_len,) = struct.unpack_from("<Q", data, pos)
expected = struct.pack("<IIB6q", 1, 1, 7, 0, 10, -5, -14, -4, -19)
assert payload_len == len(expected) and data[pos + 8:-4] == expected
PY

e2e_stop "$E2E_ID"
start_mapper mapper --restore
zr inspect "$E2E_ID" --brief
assert_exit 0
assert_field "$ZORN_OUT" result.generation "$new_gen"
[ "$(state_value)" = "$saved" ] || e2e_fail "restarted state differs from the checkpoint"
zr eval "$E2E_ID" 'apply(in state.transform, 50)'
assert_exit 0
assert_field "$ZORN_OUT" result.value 36
e2e_stop "$E2E_ID"
e2e_assert_clean
printf '%s\n' '{"case":"checkpoint","target":"Sub","restored":true,"fresh_result":36}'

echo 'PASS functions: 5 cases'
