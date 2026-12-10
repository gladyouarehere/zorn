#!/bin/sh
# A file opened at init is the only copy of the value: reopening it loses the edit.
set -u
here=$(cd "$(dirname "$0")" && pwd)
. "${E2E_LIB:-$here/../lib}/common.sh"
e2e_init
cd "$E2E_TMP" || exit 1
cat > file.zornproj <<'EOF'
{"format":"zorn.project/v3","sources":["main.zorn"],"native":{"sources":["binding.c"],"libraries":[]}}
EOF
cat > main.zorn <<'EOF'
struct Resource { unused: u8 }
extern "C" fn acquire() caps [native] -> Handle<Resource>;
extern "C" fn write_value(resource: Handle<Resource>, value: i32) caps [native] -> i32;
extern "C" fn measure(resource: Handle<Resource>) caps [native] -> i32;
struct State { resource: Handle<Resource>, value: i32 }
cell filetest { state: State; caps: [native]; }
fn filetest.init() caps [native] -> State { return State { resource: acquire(), value: 0 }; }
fn filetest.step(inout s: State, dt: f64) caps [native] -> void { s.value = measure(s.resource); }
EOF
cat > binding.c <<'EOF'
#include <stdio.h>
#include <stdint.h>
struct Resource;
struct Resource *acquire(void) { return (struct Resource *)tmpfile(); }
int32_t write_value(struct Resource *r, int32_t value) { return r ? fputc(value, (FILE *)r) : -1; }
int32_t measure(struct Resource *r) {
    FILE *f = (FILE *)r;
    if (!f) return -1;
    rewind(f);
    return fgetc(f) + 1;
}
EOF
e2e_start file.zornproj --allow-native --paused
inspect() { zr inspect "$E2E_SOCKET" --brief; assert_exit 0; }
step_value() {
    zr tick "$E2E_SOCKET" 1; assert_exit 0
    zr state "$E2E_SOCKET" --path value; assert_exit 0
    assert_field "$ZORN_OUT" result.value "$1"
}
inspect
assert_field "$ZORN_OUT" result.native_adapter_patch true
base=$(json_field "$ZORN_OUT" result.ir_hash); gen=$(json_field "$ZORN_OUT" result.generation)
zr exec "$E2E_SOCKET" 'return write_value(state.resource, 37);' --returns i32; assert_exit 0
assert_field "$ZORN_OUT" result.value 37
step_value 38
# Native-only edit: same IR hash, distinct generation and implementation.
sed -i 's/fgetc(f) + 1/fgetc(f) + 2/' binding.c
apply() { zr apply "$E2E_SOCKET" file.zornproj --base "$base" --allow-native --base-generation "$1"; }
apply "$gen"; assert_exit 0
assert_field "$ZORN_OUT" result.ir_hash "$base"
second=$(json_field "$ZORN_OUT" result.new_gen)
step_value 39
apply "$gen"; assert_exit 1; assert_field "$ZORN_OUT" error.code E_PATCH_STALE_BASE
# New import plus changed cell in a single generation, consuming the original handle.
printf '%s\n' 'int32_t twice(struct Resource *r) { return measure(r) * 2; }' >> binding.c
sed -i '/extern "C" fn measure/p; s/^extern "C" fn measure/extern "C" fn twice/; s/s.value = measure/s.value = twice/' main.zorn
apply "$second"; assert_exit 0
base=$(json_field "$ZORN_OUT" result.ir_hash); third=$(json_field "$ZORN_OUT" result.new_gen)
step_value 78
# A failing probation must not retain the candidate adapter in later operations.
sed -i 's/fgetc(f) + 2/fgetc(f) + 3/' binding.c
sed -i 's/s.value = twice(s.resource);/s.value = twice(s.resource); assert false;/' main.zorn
apply "$third"; assert_exit 4; assert_field "$ZORN_OUT" error.code E_PROBATION_TRAP
step_value 78
zr rollback "$E2E_SOCKET" --gen "$second" --probation-ticks 0; assert_exit 0
step_value 39
zr rollback "$E2E_SOCKET" --gen "$gen" --probation-ticks 0; assert_exit 0
step_value 38
e2e_stop "$E2E_SOCKET"
