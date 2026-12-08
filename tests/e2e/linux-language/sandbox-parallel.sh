#!/bin/sh
. "${E2E_LIB:=$(cd "$(dirname "$0")/../lib" && pwd)}/common.sh"
[ "$(uname -s)" = Linux ] || e2e_skip 'sandbox parallel requires Linux'
command -v Xvfb >/dev/null || e2e_skip 'sandbox parallel requires Xvfb'
command -v pkg-config >/dev/null && pkg-config --exists sdl2 x11 xtst || e2e_skip 'SDL2, X11 and XTest development files required'
e2e_init
provider_pid= xvfb_pid=
cleanup() {
    saved=$?
    trap - EXIT
    for pid in "$provider_pid" "$xvfb_pid"; do
        if [ -n "$pid" ]; then kill "$pid" 2>/dev/null || :; wait "$pid" 2>/dev/null || :; fi
    done
    (exit "$saved")
    e2e_cleanup
}
trap cleanup EXIT
root=$(cd "$E2E_LIB/../../.." && pwd)
e2e_build_toolchain
e2e_build_provider window
${CC:-cc} -std=c17 -O2 -Wall -Wextra -Wpedantic -Werror $(pkg-config --cflags x11 xtst) \
    "$root/examples/sandbox/tests/x11.c" -o "$E2E_TMP/x11" $(pkg-config --libs x11 xtst) || e2e_fail 'build X11 oracle'
. "$E2E_LIB/xvfb.sh"
xvfb_start "$E2E_TMP" -screen 0 640x480x24 -nolisten tcp -noreset || e2e_fail "Xvfb did not start: $(cat "$E2E_TMP/xvfb.log")"
DISPLAY=$xvfb_display SDL_VIDEODRIVER=x11 XAUTHORITY=$E2E_TMP/Xauthority
ZORN_WINDOW_SOCKET=$E2E_TMP/window.sock
export DISPLAY SDL_VIDEODRIVER XAUTHORITY ZORN_WINDOW_SOCKET
"$E2E_PROVIDER" --trace "$E2E_TMP/window-trace.jsonl" >"$E2E_TMP/provider.log" 2>&1 &
provider_pid=$!
tries=0
while [ ! -S "$ZORN_WINDOW_SOCKET" ]; do
    tries=$((tries + 1))
    [ "$tries" -lt 100 ] && kill -0 "$provider_pid" 2>/dev/null || e2e_fail "window provider did not start: $(cat "$E2E_TMP/provider.log")"
    sleep .05
done

e2e_start "$root/examples/sandbox/sandbox.zornproj" --tick-ms 16 --dt measured --grant window
report=${SANDBOX_PARALLEL_REPORT:-$E2E_TMP/report.json}
python3 -B "$root/bench/sandbox/parallel.py" \
    --zorn "$ZORN" --target "$E2E_ID" --endpoint "$E2E_SOCKET" \
    --oracle "$E2E_TMP/x11" --xvfb-pid "$xvfb_pid" \
    --trace "$E2E_TMP/window-trace.jsonl" --pid "$E2E_PID" --tmp "$E2E_TMP" \
    --output "$report" --agents 3 || e2e_fail "sandbox parallel failed: $(cat "$E2E_TMP/provider.log")"
python3 -B - "$report" "$E2E_PID" <<'PY' || e2e_fail 'sandbox parallel report validation failed'
import json
import sys


def require(condition, message):
    if not condition:
        raise ValueError(message)


def integer(value):
    return type(value) is int


try:
    with open(sys.argv[1], encoding='utf-8') as f:
        report = json.load(f)
    require(isinstance(report, dict), 'report must be an object')
    require(report.get('status') == 'ok', 'status must be ok')
    require(integer(report.get('agents')) and report['agents'] == 3, 'expected three agents')
    edits = report.get('edits')
    require(isinstance(edits, list) and len(edits) == 10, 'expected ten edits')
    ids, kinds, agents = set(), set(), set()
    for edit in edits:
        require(isinstance(edit, dict), 'each edit must be an object')
        ident = edit.get('id')
        require(integer(ident) and ident in range(1, 11) and ident not in ids,
                f'invalid or duplicate edit id: {ident!r}')
        ids.add(ident)
        agents.add(edit.get('agent'))
        require(edit.get('status') == 'landed', f'edit {ident} did not land')
        kind = edit.get('kind')
        require(kind in ('exec', 'patch'), f'edit {ident} has invalid kind: {kind!r}')
        kinds.add(kind)
        landed, frame = edit.get('landed_ns'), edit.get('frame_ns')
        require(integer(landed) and integer(frame) and frame >= landed,
                f'edit {ident} has invalid landed/frame timestamps')
        require(integer(edit.get('hud_pixels')) and edit['hud_pixels'] > 0,
                f'edit {ident} has no HUD pixels')
        require(edit.get('verified') is True, f'edit {ident} did not retain its value')
        require(isinstance(edit.get('probe_rgb'), list) and len(edit['probe_rgb']) == 3
                and all(integer(v) and 0 <= v <= 255 for v in edit['probe_rgb'])
                and edit.get('probe_before_rgb') != edit['probe_rgb'],
                f'edit {ident} lacks a changed live-value probe in the presented frame')
        require(integer(edit.get('scene_pixels_changed')) and edit['scene_pixels_changed'] > 0,
                f'edit {ident} has no changed scene pixels')
        if ident in (1, 2):
            require(integer(edit.get('scene_color_pixels')) and edit['scene_color_pixels'] > 3,
                    f'edit {ident} has no visible color pixels')
    require(ids == set(range(1, 11)) and kinds == {'exec', 'patch'}, 'missing edit ids or kinds')
    require(agents == {1, 2, 3}, 'the ten edits did not involve all three agents')
    retries = report.get('retries')
    require(isinstance(retries, list) and retries, 'expected at least one reported stale-base retry')
    for retry in retries:
        require(isinstance(retry, dict) and 'edit' in retry and 'attempt' in retry
                and isinstance(retry.get('cause'), str) and retry['cause'].strip(),
                f'invalid retry: {retry!r}')
    conflicts = report.get('conflicts')
    require(isinstance(conflicts, list) and len(conflicts) == 1, 'expected one conflict')
    conflict = conflicts[0]
    require(isinstance(conflict, dict) and all(key in conflict for key in ('property', 'landed', 'rejected', 'cause'))
            and conflict['property'] and conflict['landed'] != conflict['rejected'] and conflict['cause'],
            f'invalid conflict: {conflict!r}')
    gaps = report.get('frame_gaps')
    require(isinstance(gaps, dict), 'frame_gaps must be an object')
    require(all(integer(gaps.get(key)) and gaps[key] > 0 for key in ('p95_ns', 'max_ns', 'intervals'))
            and gaps['max_ns'] >= gaps['p95_ns'], 'invalid frame gaps')
    require(report.get('window') and integer(report.get('pid')) and report['pid'] == int(sys.argv[2])
            and isinstance(report.get('clock'), str) and report['clock'].strip(), 'invalid window, pid or clock metadata')
except (OSError, ValueError, TypeError) as exc:
    print(f'invalid sandbox parallel report {sys.argv[1]}: {exc}', file=sys.stderr)
    sys.exit(1)
print(f'validated sandbox parallel report: {sys.argv[1]}')
PY
python3 -B - "$ZORN" "$E2E_SOCKET" <<'PY' || e2e_fail 'HUD picking or clipping failed'
import json
import subprocess
import sys
import time

zorn, target = sys.argv[1:]
def run(*args):
    p = subprocess.run([zorn, '--json', *map(str, args)], capture_output=True, text=True, timeout=120)
    if p.returncode:
        raise RuntimeError(f'{args}: {p.stdout} {p.stderr}')
    reply = json.loads(p.stdout)
    assert reply['ok'], reply
    return reply['result']

def state(path, *args):
    return run('state', target, '--path', path, *args)['value']

def pick(frame, x, y):
    return run('call', target, 'pick', frame, x, y)['value']

run('pause', target)
frame = state('frames')
assert pick(frame, 5, 5)['status'] == 'Occluded'
assert pick(frame, 319, 179)['status'] == 'Ready'
run('exec', target, 'state.render_width = 32; state.render_height = 24;')
for _ in range(20):
    run('tick', target, 1)
    if state('image.width') == 32:
        break
    time.sleep(.05)
assert state('image.width') == 32 and state('image.height') == 24
frame = state('frames')
assert pick(frame, 5, 5)['status'] == 'Occluded'
assert pick(frame, 0, 0)['status'] == 'Ready'
ids = state('image.ids', '--limit', 4096)
regions = run('call', target, 'visible', frame)['value']['regions']
assert 10 in ids
for ident, region in enumerate(regions):
    points = [i for i, value in enumerate(ids) if value == ident]
    assert region['visible'] == bool(points), (ident, region)
    if points:
        xs, ys = [i % 32 for i in points], [i // 32 for i in points]
        assert (region['x'], region['y'], region['width'], region['height']) == (
            min(xs), min(ys), max(xs) - min(xs) + 1, max(ys) - min(ys) + 1), (ident, region)
print('validated HUD pick occlusion and clipped 32x24 frame')
PY
e2e_stop "$E2E_ID"
e2e_assert_clean
