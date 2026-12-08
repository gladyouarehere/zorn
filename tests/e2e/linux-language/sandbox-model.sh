#!/bin/sh
. "${E2E_LIB:=$(cd "$(dirname "$0")/../lib" && pwd)}/common.sh"
[ "$(uname -s)" = Linux ] || e2e_skip 'sandbox model requires Linux'
command -v Xvfb >/dev/null || e2e_skip 'sandbox model requires Xvfb'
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
"$E2E_PROVIDER" >"$E2E_TMP/provider.log" 2>&1 &
provider_pid=$!
tries=0
while [ ! -S "$ZORN_WINDOW_SOCKET" ]; do
    tries=$((tries + 1))
    [ "$tries" -lt 100 ] && kill -0 "$provider_pid" 2>/dev/null || e2e_fail "window provider did not start: $(cat "$E2E_TMP/provider.log")"
    sleep .05
done
e2e_start "$root/examples/sandbox/sandbox.zornproj" --paused --tick-ms 100 --grant window
python3 - "$ZORN" "$E2E_ID" "$E2E_SOCKET" "$E2E_TMP/x11" "$xvfb_pid" "$E2E_TMP" "$root/examples/sandbox/assets" <<'PY' || e2e_fail "sandbox model acceptance failed: $(cat "$E2E_TMP/provider.log")"
import json
import math
from pathlib import Path
import socket
import statistics
import subprocess
import sys
import time

zorn, target, endpoint, oracle, server, tmp, assets = sys.argv[1:]
tmp, assets = Path(tmp), Path(assets)

def cli(*args):
    p = subprocess.run([zorn, '--json', *map(str, args)], capture_output=True, text=True, timeout=180)
    assert p.returncode == 0, (args[:2], p.stdout, p.stderr)
    result = json.loads(p.stdout)
    assert result['ok'], result
    return result['result']

def state(path, offset=None, limit=4096):
    args = ['state', target, '--path', path, '--limit', limit]
    if offset is not None:
        args += ['--offset', offset]
    return cli(*args)['value']

def evaluate(expr):
    return cli('eval', target, expr)['value']

def call(entry, *args):
    return cli('call', target, entry, *args)['value']

def name_bytes(page):
    return bytes(page['bytes'][:page['length']])

def execute(source):
    # The 10k-face literal exceeds the kernel's single-argument limit on some hosts.
    source_file = tmp / 'model-exec.zorn'
    source_file.write_text(source, encoding='utf-8')
    cli('exec', target, '-f', source_file, '--deadline-ms', 120000)

def tick():
    cli('tick', target, 1)
def rpc(method, params):
    with socket.socket(socket.AF_UNIX) as conn:
        conn.settimeout(180)
        conn.connect(endpoint)
        conn.sendall(json.dumps({'v': 1, 'id': 'model-test', 'method': method, 'params': params}).encode() + b'\n')
        with conn.makefile('rb') as stream:
            reply = json.loads(stream.readline())
    assert reply['ok'], reply
    return reply['result']

def page(path, total, size):
    result = []
    for offset in range(0, total, size):
        value = state(path, offset, min(size, total - offset))
        result.append(bytes.fromhex(value['hex']) if path.endswith('rgba') else value)
    return b''.join(result) if path.endswith('rgba') else [x for part in result for x in part]

def x11(*args):
    return subprocess.check_output([oracle, server, *map(str, args)], timeout=8, text=True).strip()

def displayed():
    rgba = page('image.rgba', 320 * 180 * 4, 16384)
    ids = page('image.ids', 320 * 180, 4096)
    assert len(rgba) == 320 * 180 * 4 and len(ids) == 320 * 180
    path = tmp / 'expected.rgba'
    path.write_bytes(rgba)
    x11('match', xid, path, 1)
    return rgba, ids

def load(name, data, x, y, z, color):
    # OBJ payload is a literal in the verified exec transaction, not a file read by the cell.
    literal = json.dumps(data, ensure_ascii=True)
    execute(f'''state.models.inbox.data = string_to_bytes(in string_from({literal}));
state.models.inbox.name = string_from("{name}");
state.models.inbox.transform = Transform {{ position: vec({x}, {y}, {z}), rotation: vec(0.0, 0.0, 0.0), scale: vec(1.0, 1.0, 1.0) }};
state.models.inbox.material = material({color}, 1.0);
state.models.inbox.pending = true;''')
    tick()
    assert not state('models.inbox.pending'), 'inbox was not consumed'

def check_entity(name, index, ident):
    execute(f'''match model_index_named(in state.models, in string_from("{name}")) {{
    Some(i) => {{ assert i == {index}usize; }}, None => {{ assert false; }},
}}
match model_index_at(in state.models, {ident}u32) {{
    Some(i) => {{ assert i == {index}usize; }}, None => {{ assert false; }},
}}
assert state.models.entities[{index}usize].id == {ident}u32;''')

xid = x11('find')
execute('state.world.car.speed = 0.0; state.world.person.speed = 0.0; state.world.sun.speed = 0.0;')
for i, (name, x, color) in enumerate([('lantern', '-2.0', '1.0, 0.2, 0.1'),
                                      ('rock', '0.0', '0.1, 0.9, 0.3'),
                                      ('sign', '2.0', '0.2, 0.3, 1.0')]):
    load(name, (assets / (name + '.obj')).read_text(), x, '3.0', '5.0', color)
    assert evaluate('state.models.problem.code == ModelError::Ok'), state('models.problem')
    assert evaluate(f'seq_len(in state.models.entities) == {i + 1}usize')
    check_entity(name, i, 1000 + i)
    _, ids = displayed()
    assert 1000 + i in ids, (name, 'no rendered pixels')
    pixel = ids.index(1000 + i)
    frame = state('frames')
    picked = call('pick', frame, pixel % 320, pixel // 320)
    assert picked['status'] == 'Ready' and picked['object']['entity'] == 'Model', picked
    assert name_bytes(picked['name']).decode() == name
    assert name_bytes(picked['entity_path']).decode() == f'state.models.entities[{i}]'
    assert name_bytes(picked['instance_path']).decode() == f'state.models.entities[{i}].material.base_color'
    assert call('visible', frame)['model_regions'][i]['visible']

# Model names belong to the accepted frame, including UTF-8 crossing a page.
pixel = ids.index(1000)
frame = state('frames')
long_name = 'a' * 127 + '🙂' + 'b' * 25
execute('state.models.entities[0usize].name = string_from(' + json.dumps(long_name, ensure_ascii=False) + ');')
assert name_bytes(call('pick', frame, pixel % 320, pixel // 320)['name']) == b'lantern'
tick()
assert call('pick', frame, pixel % 320, pixel // 320)['status'] == 'Stale'
frame = state('frames')
first = call('pick', frame, pixel % 320, pixel // 320)['name']
second = call('pick_name', frame, 1000, first['length'])
assert (name_bytes(first) + name_bytes(second)).decode() == long_name
execute('state.models.entities[0usize].name = string_from("lantern");')
tick()

# Reject each input without losing the previously accepted meshes or stopping rendering.
base = 'v 0 0 0\nv 1 0 0\nv 0 1 0\n'
bad = [
    '', '# only a comment\n', 'v\n', 'v 1\n', 'v 1 2\n', 'v 1 2 3 4\n',
    'v x 2 3\n', 'v 1 nope 3\n', 'v 1 2 nan\n', 'v 1 2 inf\n',
    'vn\n', 'vn 0 1\n', 'vn 0 0 0\n', 'vn 0 0 1 2\n',
    base + 'f\n', base + 'f 1\n', base + 'f 1 2\n', base + 'f 0 2 3\n',
    base + 'f 1 2 4\n', base + 'f -4 -2 -1\n', base + 'f 1 1 1\n',
    base + 'f 1/1 2/1 3/1\n', base + 'f 1//1 2//1 3//1\n',
    base + 'vn 0 0 1\nf 1//0 2//1 3//1\n',
    base + 'vn 0 0 1\nf 1//2 2//1 3//1\n',
    base + 'f 1/ 2/ 3/\n', base + 'f 1///1 2 3\n',
    'vt 0 0\n', 'o object\n', 'g group\n', 'usemtl material\n', 'mtllib file\n',
    'v 10001 0 0\n', 'v -10001 0 0\n', 'v 1e999 0 0\n',
    'v 0 0 0\nv 1 0 0\nv 1 1 1\nv 0 1 0\nf 1 2 3 4\n',
    'v 0 0 0\nv 2 0 0\nv 1 0.4 0\nv 2 2 0\nv 0 2 0\nf 1 2 3 4 5\n',
    base + 'f ' + '1 ' * 257 + '\n',
]
assert len(bad) >= 30
rgba, ids = displayed()
accepted_entities = state('models.entities')
probe = ids.index(1000)
for i, data in enumerate(bad):
    old_frames = state('frames')
    load(f'bad{i}', data, '0.0', '3.0', '5.0', '1.0, 1.0, 1.0')
    deadline = time.monotonic() + 8
    while state('frames') <= old_frames:
        assert time.monotonic() < deadline, (i, 'no presented frame')
        tick()
    problem = state('models.problem')
    assert problem['code'] != 'Ok' and problem['line'] >= 1 and problem['column'] >= 1, (i, data, problem)
    assert state('models.entities') == accepted_entities, (i, 'accepted entities changed')
    assert state('image.ids', probe, 1) == [1000], (i, 'previous model disappeared')
rgba, ids = displayed()
assert all(ident in ids for ident in (1000, 1001, 1002))
load('lantern', base + 'f 1 2 3\n', '0.0', '3.0', '5.0', '1.0, 1.0, 1.0')
assert state('models.problem') == {'code': 'Duplicate', 'line': 0, 'column': 0}
assert state('models.entities') == accepted_entities

# Exercise every parser bound just beyond its documented limit. Build these
# buffers inside the transaction rather than passing multi-megabyte argv values.
for name, prefix, record, count in [
    ('bytes', '', ' ', 4194305),
    ('vertices', '', 'v 0 0 0\n', 100001),
    ('normals', '', 'vn 0 0 1\n', 100001),
    ('triangles', base, 'f 1 2 3\n', 100001),
]:
    pushes = ' '.join(f'bytes_push(inout state.models.inbox.data, {b}u8);' for b in record.encode())
    execute(f'''state.models.inbox.data = string_to_bytes(in string_from({json.dumps(prefix)}));
state.models.inbox.name = string_from("limit_{name}");
state.models.inbox.transform = Transform {{ position: vec(0.0, 3.0, 5.0), rotation: vec(0.0, 0.0, 0.0), scale: vec(1.0, 1.0, 1.0) }};
state.models.inbox.material = material(1.0, 1.0, 1.0, 1.0);
for _i in 0usize..{count}usize {{ {pushes} }}
state.models.inbox.pending = true;''')
    old_frames = state('frames')
    tick()
    problem = state('models.problem')
    assert problem['code'] == 'Limit', (name, problem)
    assert problem['line'] >= 1 and problem['column'] >= 1, (name, problem)
    assert state('models.entities') == accepted_entities, (name, 'accepted entities changed')
    deadline = time.monotonic() + 8
    while state('frames') <= old_frames:
        assert time.monotonic() < deadline, (name, 'no presented frame')
        tick()
    assert state('image.ids', probe, 1) == [1000], (name, 'previous model disappeared')
_, ids = displayed()
assert all(ident in ids for ident in (1000, 1001, 1002))

def step_samples():
    samples = []
    steps = rpc('inspect', {'brief': True})['timing']['steps']
    for i in range(13):
        rpc('tick', {'count': 1})
        timing = rpc('inspect', {'brief': True})['timing']
        assert timing['steps'] == steps + 1, timing
        steps += 1
        elapsed = (timing['last_step_end_ns'] - timing['last_step_start_ns']) / 1e6
        assert elapsed >= 0
        if i >= 3:
            samples.append(elapsed)
    return samples

baseline = step_samples()

# Repeated, very small triangles exercise 10k actual raster submissions without
# making fill rate, rather than mesh traversal, dominate the measurement.
large = 'v -0.15 -0.15 0\nv 0.15 -0.15 0\nv 0 0.15 0\n' + 'f 1 2 3\n' * 10000
load('ten_thousand', large, '0.0', '4.3', '5.0', '1.0, 0.9, 0.0')
assert evaluate('state.models.problem.code == ModelError::Ok'), state('models.problem')
assert evaluate('seq_len(in state.models.entities[3usize].mesh.triangles) == 10000usize')
check_entity('ten_thousand', 3, 1003)
_, ids = displayed()
assert 1003 in ids, '10k-triangle model has no visible pixels'
samples = step_samples()
_, ids = displayed()
assert 1003 in ids and state('display_error') == 0
print(f'320x180 host step timing (3 warmup, 10 samples; 10k tiny overlapping triangles): baseline median={statistics.median(baseline):.3f}ms with-model median={statistics.median(samples):.3f}ms delta={statistics.median(samples) - statistics.median(baseline):.3f}ms p95={sorted(samples)[math.ceil(.95 * len(samples)) - 1]:.3f}ms max={max(samples):.3f}ms samples_ms={samples}', flush=True)

# A later live HUD migration must retain existing models and keep accepting new ones.
inspection = cli('inspect', target)
types = {value['name']: key for key, value in inspection['manifest']['types'].items()}
hud = (assets.parent / 'hud' / 'install.patch.zorn').read_text()
hud = hud.replace('{{ir_hash}}', inspection['ir_hash']).replace('{{type_hash:Sandbox}}', types['Sandbox'])
patch = tmp / 'hud.patch.zorn'
patch.write_text(hud)
cli('patch', target, patch, '--probation-ticks', 1)
execute('state.hud_ids[0usize] = 1u32; state.hud_count = 1u32;')
tick()
_, ids = displayed()
pixel = ids.index(1000)
frame = state('frames')
assert name_bytes(call('pick', frame, pixel % 320, pixel // 320)['name']) == b'lantern'
assert call('pick', frame, 5, 4)['status'] == 'Occluded'
load('post_hud', base + 'f 1 2 3\n', '4.0', '3.0', '5.0', '1.0, 0.7, 0.1')
assert state('models.problem')['code'] == 'Ok'
_, ids = displayed()
assert 1004 in ids, 'model loaded after HUD migration is not visible'
print(f'PASS sandbox models: 3 original assets, {len(bad)} rejected inputs, 10k triangles and X11 pixels', flush=True)
PY
e2e_stop "$E2E_ID"
e2e_assert_clean
