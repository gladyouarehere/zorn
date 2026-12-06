#!/bin/sh
# Run from the repository root after building: sh tests/e2e/linux-language/tool.sh
: "${E2E_LIB:=$(cd "$(dirname "$0")/../lib" && pwd)}"
. "$E2E_LIB/common.sh"
[ "$(uname -s)" = Linux ] || e2e_skip 'word-count requires Linux'
e2e_init
root=$(cd "$E2E_LIB/../../.." && pwd)
case $AGENTLANG in /*) ;; *) AGENTLANG=$root/$AGENTLANG ;; esac
rt=${AGENTLANG_HOST:-$root/runtime/build/agentlang-host}
case $rt in /*) ;; *) rt=$root/$rt ;; esac
prefix=$E2E_TMP/install
(cd "$root" && AL_CLI="$AGENTLANG" AL_RUNTIME="$(dirname "$rt")" sh packaging/linux/install.sh install "$prefix") || e2e_fail 'install toolchain'
ln -s "$E2E_TMP/unrelated" "$prefix/bin/word-count" || e2e_fail 'create existing link'
if sh "$root/examples/word-count/install.sh" "$prefix" >"$E2E_TMP/refused.out" 2>&1; then
    e2e_fail 'installer accepted existing link'
fi
[ -L "$prefix/bin/word-count" ] && [ ! -e "$E2E_TMP/unrelated" ] || e2e_fail 'installer changed existing link'
rm "$prefix/bin/word-count" || e2e_fail 'remove test link'
sh "$root/examples/word-count/install.sh" "$prefix" || e2e_fail 'install word-count'

python3 - "$prefix/bin/word-count" "$E2E_TMP" <<'PY' || e2e_fail 'word-count acceptance'
from collections import Counter
from pathlib import Path
import fcntl
import os
import subprocess
import sys

program, tmp = sys.argv[1:]
root = Path(tmp)
env = dict(os.environ)
env.pop('AGENTLANG_FILES_ROOT', None)

def expected(text):
    counts = Counter(text.split())
    return ''.join(f'{word}\t{counts[word]}\n' for word in sorted(counts)).encode()

def run(cwd, args=(), data=None, files_root=None):
    settings = dict(env)
    if files_root is not None:
        settings['AGENTLANG_FILES_ROOT'] = str(files_root)
    return subprocess.run([program, *args], cwd=cwd, env=settings, input=data,
                          stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=30)

def ok(result, output):
    assert result.returncode == 0, (result.returncode, result.stderr)
    assert result.stdout == output, (result.stdout, output)
    assert result.stderr == package_warnings, result.stderr

def failed(result, message, status=1):
    assert result.returncode == status, (result.returncode, result.stderr)
    assert not result.stdout, result.stdout
    assert message in result.stderr, result.stderr

# The CLI prints package verification warnings after running the tool.
empty = run(root, data=b'')
package_warnings = empty.stderr
assert not package_warnings or package_warnings.startswith(b'warning['), package_warnings
ok(empty, b'')

# More than one map growth, mixed scripts, repeated words, Unicode separators, and EOF in a word.
text = ('z café alpha café\u00a0β\u2003alpha\n' +
        ' '.join(f'word{i:02}' for i in range(25)) + ' z Élan 🙂')
for name in ('fresh-one', 'fresh-two'):
    directory = root / name
    (directory / 'nested').mkdir(parents=True)
    (directory / 'nested' / 'input name.txt').write_text(text, encoding='utf-8')
    ok(run(directory, ['nested/input name.txt'], files_root=directory), expected(text))
    ok(run(directory, data=text.encode()), expected(text))

work = root / 'fresh-one'
ok(run(work, data=' \t\r\n\u2003'.encode()), b'')
# Exercise every Unicode White_Space separator and multi-digit counts.
separators = [*range(9, 14), 0x20, 0x85, 0xa0, 0x1680, *range(0x2000, 0x200b),
              0x2028, 0x2029, 0x202f, 0x205f, 0x3000]
text = ''.join('a' + chr(c) for c in separators) + 'a'
ok(run(work, data=text.encode()), expected(text))
# Long words, embedded NUL, and the largest Unicode scalar are kept byte-for-byte.
text = 'é' * 4097 + ' a\0b \U0010ffff ' + ('many ' * 123)
(work / 'large').write_text(text, encoding='utf-8')
ok(run(work, ['large'], files_root=work), expected(text))
ok(run(work, data=text.encode()), expected(text))
# A four-byte scalar and a Unicode separator straddle the 4096-byte read boundary.
for value in ('🙂', '\u2003'):
    text = ' ' * 4095 + value + 'alpha alpha'
    ok(run(work, data=text.encode()), expected(text))
# Invalid leading bytes, overlong encodings, surrogates, out-of-range and truncated scalars.
for data in (b'good \xff', b'\x80', b'\xc0\x80', b'\xe0\x80\x80', b'\xf0\x80\x80\x80',
             b'\xed\xa0\x80', b'\xf4\x90\x80\x80', b'\xf0\x9f\x99'):
    failed(run(work, data=data), b'not valid UTF-8')
(work / 'bad').write_bytes(b'good \xff')
failed(run(work, ['bad'], files_root=work), b'not valid UTF-8')
failed(run(work, ['missing'], files_root=work), b'cannot open file')
failed(run(work, ['nested/input name.txt']), b'cannot open file')
failed(run(work, ['../fresh-two/nested/input name.txt'], files_root=work), b'cannot open file')
(work / 'link').symlink_to(work / 'nested' / 'input name.txt')
failed(run(work, ['link'], files_root=work), b'cannot open file')
failed(run(work, ['one', 'two']), b'usage:', 2)
# A directory descriptor makes stdin fail with EISDIR rather than behaving like an empty stream.
directory = os.open(work, os.O_RDONLY)
try:
    result = subprocess.run([program], cwd=work, env=env, stdin=directory,
                            stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=30)
finally:
    os.close(directory)
failed(result, b'input read failed')
# Keep the pipe full until the tool has had a chance to write, then release backpressure.
(work / 'backpressure').write_bytes(b'word')
for stream, args, status, message in (
    ('stdout', ['backpressure'], 0, b'word\t1\n'),
    ('stderr', ['one', 'two'], 2, b'usage: word-count [FILE]\n'),
):
    read_fd, write_fd = os.pipe()
    with os.fdopen(read_fd, 'rb') as output, os.fdopen(write_fd, 'wb') as writer:
        os.set_blocking(write_fd, False)
        padding = b'x' * fcntl.fcntl(write_fd, fcntl.F_GETPIPE_SZ)
        assert os.write(write_fd, padding) == len(padding)
        streams = dict(stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        streams[stream] = writer
        settings = dict(env, AGENTLANG_FILES_ROOT=str(work))
        with subprocess.Popen([program, *args], cwd=work, env=settings,
                              stdin=subprocess.DEVNULL, **streams) as process:
            writer.close()
            try:
                try:
                    result = process.communicate(timeout=1)
                except subprocess.TimeoutExpired:
                    pass
                else:
                    raise AssertionError((stream, 'exited while the pipe was full', result))
                assert output.read(len(padding)) == padding
                stdout, stderr = process.communicate(timeout=30)
                assert process.returncode == status, (stream, process.returncode, stdout, stderr)
                if stream == 'stdout':
                    assert stderr == package_warnings, stderr
                else:
                    assert stdout == b'', stdout
                    message += package_warnings
                assert output.read() == message, stream
            finally:
                if process.poll() is None:
                    process.kill()
# A closed output pipe is an I/O error, not success or a host crash.
read_fd, write_fd = os.pipe()
os.close(read_fd)
with os.fdopen(write_fd, 'wb') as output:
    result = subprocess.run([program], cwd=work, env=env, input=b'word', stdout=output,
                            stderr=subprocess.PIPE, timeout=30)
assert result.returncode == 1, (result.returncode, result.stderr)
assert b'output write failed' in result.stderr, result.stderr
PY
e2e_assert_clean
echo 'PASS tool: installed UTF-8 word count, deterministic ordering, files, streams and errors'
