#!/bin/sh
# Run from the repository root with the production CLI, host and process broker built.
. "${E2E_LIB:=$(cd "$(dirname "$0")/../lib" && pwd)}/common.sh"
[ "$(uname -s)" = Linux ] || e2e_skip 'process provider requires Linux'
e2e_init
root=$(cd "$E2E_LIB/../../.." && pwd)
case $AGENTLANG in /*) ;; *) AGENTLANG=$root/$AGENTLANG ;; esac
broker=${AGENTLANG_PROCESS_BROKER:-$root/runtime/build/tools/agentlang_process}
case $broker in /*) ;; *) broker=$root/$broker ;; esac
AGENTLANG_PROCESS_SOCKET=$E2E_TMP/process.sock
export AGENTLANG_PROCESS_SOCKET
broker_pid=
child_pid=
cleanup_process() {
    status=$?
    trap - EXIT INT TERM
    [ -z "$child_pid" ] || kill "$child_pid" 2>/dev/null || :
    if [ -n "$broker_pid" ]; then
        kill "$broker_pid" 2>/dev/null || :
        wait "$broker_pid" 2>/dev/null || :
    fi
    (exit "$status"); e2e_cleanup
}
trap cleanup_process EXIT
trap 'exit 130' INT TERM
"$broker" >"$E2E_TMP/broker.log" 2>&1 & broker_pid=$!
i=0
while [ ! -S "$AGENTLANG_PROCESS_SOCKET" ]; do
    kill -0 "$broker_pid" 2>/dev/null || e2e_fail 'process broker exited'
    i=$((i + 1)); [ "$i" -lt 500 ] || e2e_fail 'process broker startup timed out'
    sleep 0.01
done
child="$E2E_TMP/child with space"
pidfile=$E2E_TMP/child.pid
cat >"$child" <<EOF
#!/bin/sh
[ "\$#" -eq 2 ] && [ "\$1" = "with space" ] && [ -z "\$2" ] || exit 42
printf 'out\\000x'
printf 'err\\000y' >&2
printf '%s' \$\$ > '$pidfile'
exec /usr/bin/sleep 30
EOF
chmod 700 "$child"
prog=$E2E_TMP/process.al
cat >"$prog" <<'AL'
struct Child { unused: u8 }
extern "C" fn al_process_start(in path: Bytes, in argv: Bytes) caps [process] -> Handle<Child>;
extern "C" fn al_process_status(h: Handle<Child>) caps [process] -> i64;
extern "C" fn al_process_stdout(h: Handle<Child>, inout b: Bytes, start: usize, count: usize) caps [process] -> i64;
extern "C" fn al_process_stderr(h: Handle<Child>, inout b: Bytes, start: usize, count: usize) caps [process] -> i64;
extern "C" fn al_process_close(h: Handle<Child>) caps [process] -> bool;
struct State { child: Handle<Child>, alias: Handle<Child>, value: i64, out: Bytes, err: Bytes }
cell process_test { state: State; caps: [process]; }
AL
# Generate literal bytes instead of assuming a string-to-Bytes conversion exists.
python3 - "$child" >>"$prog" <<'PY'
import os, sys
print('fn child_path() -> Bytes {')
print('    let mut b = bytes_new();')
for byte in os.fsencode(sys.argv[1]): print(f'    bytes_push(inout b, {byte});')
print('    return move b;\n}')
print('fn child_args() -> Bytes {')
print('    let mut b = bytes_new();')
for byte in b'with space\0\0': print(f'    bytes_push(inout b, {byte});')
print('    return move b;\n}')
print('fn output_buffer() -> Bytes {')
print('    let mut b = bytes_new();')
for _ in range(5): print('    bytes_push(inout b, 0);')
print('    return move b;\n}')
PY
cat >>"$prog" <<'AL'
fn process_test.init() caps [process] -> State {
    let path = child_path();
    let args = child_args();
    let h = al_process_start(in path, in args);
    return State { child: h, alias: h, value: 0, out: output_buffer(), err: output_buffer() };
}
fn process_test.step(inout s: State, dt: f64) -> void { s.value += 1; }
fn process_test.status(in s: State) caps [process] -> i64 { return al_process_status(s.child); }
fn process_test.read_out(inout s: State) caps [process] -> i64 { return al_process_stdout(s.child, inout s.out, 0, 5); }
fn process_test.read_err(inout s: State) caps [process] -> i64 { return al_process_stderr(s.child, inout s.err, 0, 5); }
fn process_test.close(in s: State) caps [process] -> bool { return al_process_close(s.child); }
fn process_test.stale(in s: State) caps [process] -> bool {
    return al_process_status(s.alias) == -9 && !al_process_close(s.alias);
}
AL
e2e_start "$prog" --paused --grant process
host=$(json_field "$AL_OUT" result.host)
host_log=$(json_field "$AL_OUT" result.log)
kill -0 "$E2E_PID" 2>/dev/null || e2e_fail 'host exited immediately after launch'
al run "$prog" --paused
[ "$AL_RC" -ne 0 ] || e2e_fail 'process was granted by default'
assert_field "$AL_OUT" error.code E_CAP_NOT_GRANTED
kill -0 "$E2E_PID" 2>/dev/null || e2e_fail 'host exited during default-grant check'
al run "$prog" --paused --grant ''
[ "$AL_RC" -ne 0 ] || e2e_fail 'process was granted without explicit permission'
assert_field "$AL_OUT" error.code E_CAP_NOT_GRANTED
kill -0 "$E2E_PID" 2>/dev/null || e2e_fail 'host exited during denied-grant check'
al build "$prog" -o "$E2E_TMP/process.albundle"
assert_exit 0
binary=$(json_field "$AL_OUT" result.binary)
python3 - "$host" "$binary" <<'PY' || e2e_fail 'controlled host accepted native process authority'
import json, socket, subprocess, sys
peer, control = socket.socketpair()
try:
    p = subprocess.run([sys.argv[1], sys.argv[2], '--control-fd', str(control.fileno()),
                        '--grant', 'process'], pass_fds=(control.fileno(),),
                       stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=15)
    assert p.returncode != 0, p.stdout
    error = json.loads(p.stderr.decode().splitlines()[-1])['error']
    assert error['code'] == 'E_CAP_NOT_GRANTED', error
finally:
    peer.close()
    control.close()
PY
kill -0 "$E2E_PID" 2>/dev/null || e2e_fail 'host exited during controlled-host check'
i=0
while [ ! -s "$pidfile" ]; do
    i=$((i + 1)); [ "$i" -lt 500 ] || e2e_fail 'child startup timed out'
    sleep 0.01
done
child_pid=$(cat "$pidfile")
if ! kill -0 "$child_pid" 2>/dev/null; then
    al call "$E2E_ID" status
    echo "child $child_pid exited; status: $AL_OUT $AL_ERR" >&2
    [ ! -f "$host_log" ] || cat "$host_log" >&2
    e2e_fail 'child not running'
fi
al call "$E2E_ID" status
assert_exit 0
assert_field "$AL_OUT" result.value 0
al call "$E2E_ID" read_out
assert_exit 0
assert_field "$AL_OUT" result.value 5
al call "$E2E_ID" read_err
assert_exit 0
assert_field "$AL_OUT" result.value 5
al state "$E2E_ID" --path out
assert_exit 0
assert_field "$AL_OUT" result.value.hex 6f75740078
al state "$E2E_ID" --path err
assert_exit 0
assert_field "$AL_OUT" result.value.hex 6572720079
# A successful update while the child is still alive proves no child wait occupies the cell.
cat >"$E2E_TMP/template.al" <<'AL'
patch process_test base #{{ir_hash}} {
    fn process_test.step(inout s: State, dt: f64) -> void { s.value += 2; }
}
AL
e2e_template "$E2E_TMP/template.al" "$E2E_TMP/patch.al" "$E2E_ID"
al patch "$E2E_ID" "$E2E_TMP/patch.al" --snapshot full --probation-ticks 1
assert_exit 0
kill -0 "$child_pid" 2>/dev/null || e2e_fail 'child exited during update'
al state "$E2E_ID"
assert_exit 0
assert_field "$AL_OUT" result.value.value 2
# Closing a preexisting child in a failed trial must not kill it.
cat >"$E2E_TMP/template.al" <<'AL'
patch process_test base #{{ir_hash}} {
    fn process_test.step(inout s: State, dt: f64) caps [process] -> void {
        assert al_process_close(s.child);
        let path = child_path();
        let args = child_args();
        s.child = al_process_start(in path, in args);
        assert s.value == 0;
    }
}
AL
e2e_template "$E2E_TMP/template.al" "$E2E_TMP/patch.al" "$E2E_ID"
al patch "$E2E_ID" "$E2E_TMP/patch.al" --snapshot full --probation-ticks 1
assert_exit 4
assert_field "$AL_OUT" error.code E_PROBATION_TRAP
assert_field "$AL_OUT" error.details.rolled_back true
kill -0 "$child_pid" 2>/dev/null || e2e_fail 'rollback killed the preexisting child'
al call "$E2E_ID" status
assert_exit 0
assert_field "$AL_OUT" result.value 0
al call "$E2E_ID" close
assert_exit 0
assert_field "$AL_OUT" result.value true
al call "$E2E_ID" stale
assert_exit 0
assert_field "$AL_OUT" result.value true
i=0
while kill -0 "$child_pid" 2>/dev/null; do
    i=$((i + 1)); [ "$i" -lt 500 ] || e2e_fail 'closed child was not reaped'
    sleep 0.01
done
child_pid=
e2e_stop "$E2E_ID"
rm -f "$pidfile"
e2e_start "$prog" --paused --grant process
i=0
while [ ! -s "$pidfile" ]; do
    i=$((i + 1)); [ "$i" -lt 500 ] || e2e_fail 'replacement child startup timed out'
    sleep 0.01
done
child_pid=$(cat "$pidfile")
kill -0 "$child_pid" 2>/dev/null || e2e_fail 'replacement child not running'
e2e_stop "$E2E_ID"
i=0
while kill -0 "$child_pid" 2>/dev/null; do
    i=$((i + 1)); [ "$i" -lt 500 ] || e2e_fail 'host teardown did not reap child'
    sleep 0.01
done
child_pid=
e2e_assert_clean
echo 'PASS process: explicit grant, live update, rollback and close'
