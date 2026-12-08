#!/bin/sh
. "$E2E_LIB/common.sh"
e2e_init
e2e_start "$(dirname "$0")/counter.zorn" --paused --grant log
call() { zr call "$E2E_ID" "$@"; }
value() { assert_exit 0; assert_field "$ZORN_OUT" result.value "$1"; }
call plus '{"tag":"Blue","delta":5}'; value 7
call counter.add '{"delta":8,"tag":"Red"}'; value 10
call exact 18446744073709551615; value 18446744073709551615
call array '[-9223372036854775808,0]'; value -9223372036854775808
call float -1.25; value -1.25
call float '"Infinity"'; value Infinity
call single '"-Infinity"'; value -Infinity
call single '"NaN"'; value NaN
# The two decimals straddle a binary32 midpoint but are identical in binary64.
for pair in 1.00000005960464477:3f800000 1.00000005960464478:3f800001; do
    decimal=${pair%:*}; expected=${pair#*:}
    for entry in single sample; do
        case $entry in single) arg=$decimal ;; sample) arg="{\"x\":$decimal}" ;; esac
        call "$entry" "$arg"; assert_exit 0
        bits=$(json_field "$ZORN_OUT" result.value | python3 -c 'import struct,sys; print(struct.pack(">f", float(sys.stdin.read())).hex())')
        [ "$bits" = "$expected" ] || e2e_fail "$entry($arg): expected $expected, got $bits"
    done
done
call option '{"some":255}'; assert_exit 0; assert_field "$ZORN_OUT" result.value.some 255
call local 41; value 42
call log; value 10
call quiet; assert_exit 0
zr history "$E2E_ID"; assert_exit 0
for pair in 1:add 2:log 3:quiet; do
    i=${pair%:*}; fn=${pair#*:}
    assert_field "$ZORN_OUT" "result.entries.$i.kind" exec
    case $(json_field "$ZORN_OUT" "result.entries.$i.source") in
        *"counter.$fn("*) ;; *) e2e_fail "missing $fn call in history" ;;
    esac
done
call handle null; assert_exit 1; assert_field "$ZORN_OUT" error.code E_CALL_ARG_UNSUPPORTED
assert_field "$ZORN_OUT" error.details.parameter h
for x in '"foo"' '{"some":256}' '{"some":4,"extra":true}'; do
    call option "$x"; assert_exit 1; assert_field "$ZORN_OUT" error.code E_CALL_ARG
    assert_field "$ZORN_OUT" error.details.parameter x
    assert_field "$ZORN_OUT" error.details.expected 'Option<u8>'
done
call plus; assert_exit 1; assert_field "$ZORN_OUT" error.code E_CALL_ARG
call step 1.0; assert_exit 1; assert_field "$ZORN_OUT" error.code E_CALL_ARG
printf '%s' 'state.count = 23;' > "$E2E_TMP/unit.zorn"
zr exec "$E2E_ID" -f "$E2E_TMP/unit.zorn"; assert_exit 0
zr eval "$E2E_ID" - <<'EXPR'
-state.count
EXPR
value -23
zr exec "$E2E_ID" - --returns i64 <<'STMTS'
return state.count + 1;
STMTS
value 24
e2e_stop "$E2E_ID"
e2e_assert_clean
