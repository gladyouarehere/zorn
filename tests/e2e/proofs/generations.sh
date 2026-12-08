#!/bin/sh
. "$E2E_LIB/common.sh"
e2e_init
counter=$E2E_LIB/../../../examples/counter

tick() {
    zr tick "$E2E_ID" "$1"; assert_exit 0
    assert_field "$ZORN_OUT" result.tick "$2"
}
count() {
    zr state "$E2E_ID" --path count; assert_exit 0
    assert_field "$ZORN_OUT" result.value "$1"
}
patch() {
    e2e_template "$counter/$1.zorn" "$E2E_TMP/p.zorn" "$E2E_ID"
    zr patch "$E2E_ID" "$E2E_TMP/p.zorn" --probation-ticks 0; assert_exit 0
}
roundtrip() {
    zr source "$E2E_ID"; assert_exit 0
    assert_field "$ZORN_OUT" result.ir_hash "$1"
    json_field "$ZORN_OUT" result.text >"$E2E_TMP/source.zorn" || e2e_fail 'missing source'
    grep -F '/// Persistent state of the counter cell:' "$E2E_TMP/source.zorn" >/dev/null || e2e_fail 'lost inherited doc comment'
    zr check "$E2E_TMP/source.zorn"; assert_exit 0
    assert_field "$ZORN_OUT" result.ir_hash "$1"
}

e2e_start "$counter/counter.zorn" --paused
case $1 in
    swap)
        tick 3 3; count 44
        patch patch_code_only
        assert_field "$ZORN_OUT" result.new_gen 2
        count 44
        tick 2 5; count 48
        ;;
    source)
        zr inspect "$E2E_ID" --brief; assert_exit 0
        roundtrip "$(json_field "$ZORN_OUT" result.ir_hash)"
        patch patch_code_only
        roundtrip "$(json_field "$ZORN_OUT" result.ir_hash)"
        ;;
    rollback)
        patch patch_code_only
        tick 2 2; count 45
        zr rollback "$E2E_ID" --probation-ticks 0; assert_exit 0
        assert_field "$ZORN_OUT" result.mode code
        count 45
        tick 1 3; count 46
        patch patch_v2_migrate
        tick 2 5; count 50
        zr rollback "$E2E_ID" --probation-ticks 0; assert_exit 4
        assert_field "$ZORN_OUT" error.code E_ROLLBACK_NEEDS_MIGRATION
        count 50
        zr rollback "$E2E_ID" --mode snapshot --probation-ticks 0; assert_exit 0
        assert_field "$ZORN_OUT" result.discarded_ticks 2
        count 46
        tick 1 4; count 47
        ;;
    *) e2e_fail "unknown generation proof: $1" ;;
esac
e2e_stop "$E2E_ID"
e2e_assert_clean
