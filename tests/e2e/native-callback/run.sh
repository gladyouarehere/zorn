#!/bin/sh
# SQLite keeps the same progress-handler pointer and open database across these patches.
set -u
here=$(cd "$(dirname "$0")" && pwd)
. "${E2E_LIB:-$here/../lib}/common.sh"
e2e_init
pkg-config --exists sqlite3 || e2e_skip 'SQLite development files not installed'
cp "$here"/*.zorn "$here/db.zornproj" "$E2E_TMP/" || e2e_fail 'copy SQLite project'
cd "$E2E_TMP" || exit 1
e2e_start db.zornproj --allow-native --paused
query_status() {
    zr tick "$E2E_SOCKET" 1; assert_exit 0
    zr state "$E2E_SOCKET" --path status; assert_exit 0
    assert_field "$ZORN_OUT" result.value "$1"
}
patch_poll() {
    zr source "$E2E_SOCKET"; assert_exit 0
    base=$(json_field "$ZORN_OUT" result.ir_hash)
    printf 'patch dbtest base #%s { %s }\n' "$base" "$1" > change.zorn
    zr patch "$E2E_SOCKET" change.zorn --probation-ticks 0
}
query_status 0 # SQLITE_OK
# The library still holds this adapter's callback address. A joint replacement
# must fail closed; an ordinary patch of its verified callback remains valid.
zr inspect "$E2E_SOCKET" --brief; assert_exit 0
base=$(json_field "$ZORN_OUT" result.ir_hash)
zr apply "$E2E_SOCKET" db.zornproj --base "$base" --allow-native
assert_exit 2; assert_field "$ZORN_OUT" error.details.reason native_adapter_patch_unsupported
query_status 0
patch_poll 'fn poll() -> i32 { return 1; }'; assert_exit 0
previous=$(json_field "$ZORN_OUT" result.old_gen)
query_status 9 # SQLITE_INTERRUPT, without a second sqlite3_progress_handler call
patch_poll 'fn poll() -> i64 { return 0; }'; assert_exit 4
assert_field "$ZORN_OUT" error.code E_CALLBACK_MISMATCH
query_status 9
patch_poll 'fn poll() -> i32 { assert false; return 0; }'; assert_exit 0
query_status 9 # the authored failure value interrupts SQLite, not the host
zr rollback "$E2E_SOCKET" --gen "$previous" --mode code --probation-ticks 0; assert_exit 0
query_status 0
e2e_stop "$E2E_SOCKET"
