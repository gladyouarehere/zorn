#!/bin/sh
# Run from the repository root: sh tests/e2e/linux-language/files.sh
. "${E2E_LIB:=$(cd "$(dirname "$0")/../lib" && pwd)}/common.sh"
[ "$(uname -s)" = Linux ] || e2e_skip 'filesystem acceptance test requires Linux'
e2e_init

mkdir "$E2E_TMP/root" "$E2E_TMP/root/sub" || e2e_fail 'create filesystem root'
printf 'do not overwrite' >"$E2E_TMP/root/sub/occupied"
printf 'outside' >"$E2E_TMP/outside"
ln -s "$E2E_TMP/outside" "$E2E_TMP/root/sub/link" || e2e_fail 'create symlink'
ZORN_FILES_ROOT=$E2E_TMP/root
export ZORN_FILES_ROOT

cat >"$E2E_TMP/imports.zorn" <<'ZORN'
struct FileDir { unused: u8 }
struct File { unused: u8 }
extern "C" fn zorn_files_root() caps [files] -> Handle<FileDir>;
extern "C" fn zorn_files_dir_open(dir: Handle<FileDir>, in name: Bytes) caps [files] -> Handle<FileDir>;
extern "C" fn zorn_files_open(dir: Handle<FileDir>, in name: Bytes, flags: u32) caps [files] -> Handle<File>;
extern "C" fn zorn_files_open_error(dir: Handle<FileDir>) caps [files] -> i64;
extern "C" fn zorn_files_next(dir: Handle<FileDir>, inout buffer: Bytes, start: usize) caps [files] -> i64;
extern "C" fn zorn_files_read(file: Handle<File>, inout buffer: Bytes, start: usize, count: usize) caps [files] -> i64;
extern "C" fn zorn_files_write(file: Handle<File>, in buffer: Bytes, start: usize, count: usize) caps [files] -> i64;
extern "C" fn zorn_files_sync(file: Handle<File>, data_only: bool) caps [files] -> i64;
extern "C" fn zorn_files_rename(from: Handle<FileDir>, in old: Bytes, to: Handle<FileDir>, in new: Bytes) caps [files] -> i64;
extern "C" fn zorn_files_unlink(dir: Handle<FileDir>, in name: Bytes) caps [files] -> i64;
extern "C" fn zorn_files_close(file: Handle<File>) caps [files] -> bool;
extern "C" fn zorn_files_dir_close(dir: Handle<FileDir>) caps [files] -> bool;
ZORN
# Generate byte names without relying on string encoding or additional platform imports.
python3 - "$E2E_TMP/names.zorn" <<'PY' || e2e_fail 'generate names'
import sys
with open(sys.argv[1], 'w') as f:
    for var, name in [('sub', b'sub'), ('payload', b'payload'),
                      ('renamed', b'renamed'), ('occupied', b'occupied'),
                      ('missing', b'missing'), ('parent', b'..'), ('link', b'link')]:
        f.write(f'let mut {var} = bytes_new();\n')
        for byte in name:
            f.write(f'bytes_push(inout {var}, {byte});\n')
PY
cat "$E2E_TMP/imports.zorn" "$E2E_TMP/names.zorn" >"$E2E_TMP/files.zorn"
cat >>"$E2E_TMP/files.zorn" <<'ZORN'
let root = zorn_files_root();
let dir = zorn_files_dir_open(root, in sub);
let absent = zorn_files_open(dir, in missing, 1);
assert zorn_files_open_error(dir) == -2;
let mut buf = bytes_new();
for i in 0..6000usize { bytes_push(inout buf, cast<u8>(i % 251usize)); }
assert zorn_files_read(absent, inout buf, 0, 1) == -9;
let escaped = zorn_files_open(dir, in parent, 1);
assert zorn_files_open_error(dir) < 0;
assert zorn_files_read(escaped, inout buf, 0, 1) == -9;
let linked = zorn_files_open(dir, in link, 1);
assert zorn_files_open_error(dir) < 0;
assert zorn_files_read(linked, inout buf, 0, 1) == -9;

// CREATE | EXCLUSIVE | WRITE: a 6000-byte request is capped at 4096.
let out = zorn_files_open(dir, in payload, 14);
assert zorn_files_write(out, in buf, 6001, 0) == -22;
assert zorn_files_write(out, in buf, 0, 6000) == 4096;
assert zorn_files_write(out, in buf, 4096, 1904) == 1904;
assert zorn_files_sync(out, true) == 0;
assert zorn_files_sync(out, false) == 0;
assert zorn_files_close(out);
assert zorn_files_sync(out, true) == -9;
assert zorn_files_sync(out, false) == -9;
let input = zorn_files_open(dir, in payload, 1);
let mut readback = bytes_new();
for _i in 0..6000usize { bytes_push(inout readback, 0); }
assert zorn_files_read(input, inout readback, 0, 6000) == 4096;
assert zorn_files_read(input, inout readback, 4096, 1904) == 1904;
assert zorn_files_read(input, inout readback, 0, 1) == 0;
for i in 0..6000usize { assert bytes_get(in readback, i) == cast<u8>(i % 251usize); }
assert zorn_files_close(input);

let mut entry = bytes_new();
for _i in 0..256usize { bytes_push(inout entry, 0); }
let mut found = false;
while true {
    let n = zorn_files_next(dir, inout entry, 1);
    assert n >= 0;
    if n == 0 { break; }
    if n == 7 {
        let mut same = true;
        for i in 0..7usize {
            if bytes_get(in entry, i + 1) != bytes_get(in payload, i) { same = false; }
        }
        if same { found = true; }
    }
}
assert found;
assert zorn_files_rename(dir, in payload, dir, in occupied) < 0;
assert zorn_files_rename(dir, in payload, dir, in renamed) == 0;
assert zorn_files_dir_close(dir);
assert zorn_files_dir_close(root);
ZORN

# An explicit empty grant must reject the program before it changes the directory.
zr run "$E2E_TMP/files.zorn" --grant ''
assert_exit 4
assert_field "$ZORN_OUT" error.code E_CAP_NOT_GRANTED
[ ! -e "$E2E_TMP/root/sub/payload" ] && [ ! -e "$E2E_TMP/root/sub/renamed" ] || e2e_fail 'denied program changed files'

zr run "$E2E_TMP/files.zorn" --grant files
assert_exit 0
assert_field "$ZORN_OUT" result.exit_status 0
python3 - "$E2E_TMP" <<'PY' || e2e_fail 'filesystem contents differ'
from pathlib import Path
import sys
root = Path(sys.argv[1])
sub = root / 'root' / 'sub'
assert (sub / 'renamed').read_bytes() == bytes(i % 251 for i in range(6000))
assert not (sub / 'payload').exists()
assert (sub / 'occupied').read_bytes() == b'do not overwrite'
assert (root / 'outside').read_bytes() == b'outside'
assert (sub / 'link').is_symlink()
PY

cat "$E2E_TMP/imports.zorn" "$E2E_TMP/names.zorn" >"$E2E_TMP/delete.zorn"
cat >>"$E2E_TMP/delete.zorn" <<'ZORN'
let root = zorn_files_root();
let dir = zorn_files_dir_open(root, in sub);
assert zorn_files_unlink(dir, in renamed) == 0;
assert zorn_files_unlink(dir, in renamed) == -2;
assert zorn_files_dir_close(dir);
assert zorn_files_dir_close(root);
ZORN
zr run "$E2E_TMP/delete.zorn" --grant files
assert_exit 0
assert_field "$ZORN_OUT" result.exit_status 0
[ ! -e "$E2E_TMP/root/sub/renamed" ] || e2e_fail 'unlink left renamed file'
e2e_assert_clean
echo 'PASS files: grant, confinement, transfer, EOF, enumeration, rename and unlink'
