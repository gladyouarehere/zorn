#!/bin/sh
# Run with the production CLI and host built: sh tests/e2e/linux-language/streams.sh
: "${E2E_LIB:=$(cd "$(dirname "$0")/../lib" && pwd)}"
. "$E2E_LIB/common.sh"
e2e_init

python3 - "$ZORN" "$E2E_LIB/../../conformance/check/pass/streams-filter.zorn" "$E2E_TMP" <<'PY' || exit 1
import errno
import fcntl
import json
import os
from pathlib import Path
import subprocess as sp
import sys

cli, filter_path, tmp = sys.argv[1:]

def program(name, text):
    path = Path(tmp, name + '.zorn')
    path.write_text(text)
    return path

def run(path, *args, data=b'', stdout=sp.PIPE, as_json=False):
    command = [cli] + (['--json'] if as_json else []) + ['run', path, *args]
    return sp.run(command, input=data, stdout=stdout, stderr=sp.PIPE, timeout=30)

binary = bytes(range(256)) * 17 + b'\x00\xff\x00'
p = run(filter_path, data=binary)
assert (p.returncode, p.stdout, p.stderr) == (0, binary, b''), (p.returncode, p.stderr)
p = run(filter_path)
assert (p.returncode, p.stdout, p.stderr) == (0, b'', b''), p
print('{"case":"binary_filter_and_eof"}')

read = 'extern "C" fn zorn_stdin_read(inout b: Bytes, at: usize, count: usize) caps [stdin] -> i64;\n'
out = 'extern "C" fn zorn_stdout_write(in b: Bytes, at: usize, count: usize) caps [stdout] -> i64;\n'
err = 'extern "C" fn zorn_stderr_write(in b: Bytes, at: usize, count: usize) caps [stderr] -> i64;\n'
short_read = program('short-read', read + out + err + f'''
let mut b = bytes_new();
for _i in 0..8usize {{ bytes_push(inout b, 0x7f); }}
assert zorn_stdin_read(inout b, 1, 18446744073709551615usize) == -{errno.EINVAL};
assert zorn_stdout_write(in b, 9, 0) == -{errno.EINVAL};
assert zorn_stdin_read(inout b, 8, 0) == 0;
assert zorn_stdin_read(inout b, 1, 6) == 3;
assert zorn_stdin_read(inout b, 1, 6) == 0;
assert zorn_stdout_write(in b, 0, 5) == 5;
assert zorn_stderr_write(in b, 1, 3) == 3;
''')
p = run(short_read, data=b'\x80\x00\xff')
assert (p.returncode, p.stdout, p.stderr) == (0, b'\x7f\x80\x00\xff\x7f', b'\x80\x00\xff'), p
print('{"case":"short_read_and_checked_windows"}')
p = run(short_read, data=b'\x80\x00\xff', as_json=True)
assert p.returncode == 0 and p.stderr == b'\x7f\x80\x00\xff\x7f\x80\x00\xff', p
assert p.stdout.count(b'\n') == 1 and json.loads(p.stdout)['result']['run_once'], p

trap = program('binary-stderr-before-trap', err + '''
let mut b = bytes_new();
bytes_push(inout b, 0xff);
assert zorn_stderr_write(in b, 0, 1) == 1;
assert false;
''')
p = run(trap, as_json=True)
assert p.returncode == 4 and p.stderr.startswith(b'\xff'), p
assert json.loads(p.stdout)['error']['code'] == 'E_INIT_FAILED', p
print('{"case":"binary_stderr_and_json_envelope"}')

short_write = program('short-write', out + f'''
let mut b = bytes_new();
for i in 0..8192usize {{ bytes_push(inout b, cast<u8>(i % 251usize)); }}
assert zorn_stdout_write(in b, 0, 8192) == 4096;
assert zorn_stdout_write(in b, 4096, 4096) == -{errno.EAGAIN};
''')
r, w = os.pipe2(os.O_NONBLOCK)
try:
    assert fcntl.fcntl(w, fcntl.F_SETPIPE_SZ, 4096) == 4096
    p = run(short_write, stdout=w)
    assert (p.returncode, p.stderr) == (0, b''), p
    assert os.read(r, 4096) == bytes(i % 251 for i in range(4096))
finally:
    os.close(r)
    os.close(w)
print('{"case":"short_write_and_would_block"}')

closed = program('closed-pipe', out + f'''
let mut b = bytes_new();
bytes_push(inout b, 0xff);
assert zorn_stdout_write(in b, 0, 1) == -{errno.EPIPE};
''')
r, w = os.pipe()
os.close(r)
try:
    p = run(closed, stdout=w)
    assert (p.returncode, p.stderr) == (0, b''), p
finally:
    os.close(w)
print('{"case":"closed_pipe_returns_epipe"}')

for flags, code in [(('--grant', 'stdout,stderr'), 'E_CAP_NOT_GRANTED'),
                    (('--step-deadline-ms', '1'), 'E_IMPORT_UNAVAILABLE')]:
    p = run(short_read, *flags, as_json=True)
    assert p.returncode == 4 and json.loads(p.stdout)['error']['code'] == code, p
print('{"case":"missing_grant_and_deadline_refused"}')
PY
e2e_assert_clean
