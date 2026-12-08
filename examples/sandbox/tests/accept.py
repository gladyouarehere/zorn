#!/usr/bin/env python3
import json
import math
import os
from pathlib import Path
import socket
import statistics
import subprocess
import sys
import time

zorn, target, endpoint, oracle, server, tmp = sys.argv[1:]
tmp = Path(tmp)

def cli(*args):
    p = subprocess.run([zorn, '--json', *map(str, args)], capture_output=True, text=True, timeout=120)
    if p.returncode:
        raise AssertionError(f'zorn {args}: {p.stdout} {p.stderr}')
    data = json.loads(p.stdout)
    assert data['ok'], data
    return data['result']

def state(path, offset=None, limit=4096):
    args = ['state', target, '--path', path, '--limit', limit]
    if offset is not None:
        args += ['--offset', offset]
    return cli(*args)['value']

def execute(source):
    cli('exec', target, source)

def tick():
    cli('tick', target, 1)

def x11(*args):
    return subprocess.check_output([oracle, server, *map(str, args)], timeout=8, text=True).strip()

def rpc(method, params):
    with socket.socket(socket.AF_UNIX) as conn:
        conn.settimeout(120)
        conn.connect(endpoint)
        conn.sendall(json.dumps({'v': 1, 'id': 'accept', 'method': method, 'params': params}).encode() + b'\n')
        with conn.makefile('rb') as stream:
            result = json.loads(stream.readline())
    assert result['ok'], result
    return result['result']

def pixels(path, total, page):
    parts = []
    for offset in range(0, total, page):
        value = state(path, offset, min(page, total - offset))
        parts.append(bytes.fromhex(value['hex']) if path.endswith('rgba') else value)
    if path.endswith('rgba'):
        result = b''.join(parts)
    else:
        result = [item for part in parts for item in part]
    assert len(result) == total, (path, len(result), total)
    return result

def frame(with_ids=False):
    rgba = pixels('image.rgba', 320 * 180 * 4, 16384)
    return (rgba, pixels('image.ids', 320 * 180, 4096)) if with_ids else rgba

def displayed(data, scale=1):
    path = tmp / 'expected.rgba'
    path.write_bytes(data)
    x11('match', xid, path, scale)

def close(a, b):
    return math.isclose(float(a), b, abs_tol=1e-5)

def vector(actual, expected):
    assert all(close(actual[k], v) for k, v in zip(('x', 'y', 'z'), expected)), (actual, expected)

world = state('world')
entities = {
    'terrain': ('Terrain', 'Terrain', (0, -.7, 0), (1, 1, 1)),
    'house': ('Box', 'House', (-3.2, .8, -5), (2.4, 2.2, 2.4)),
    'tree_a_trunk': ('Cylinder', 'Trunk', (-6, .3, -2), (.5, 2.2, .5)),
    'tree_a_crown': ('Sphere', 'Leaves', (-6, 2, -2), (2, 2, 2)),
    'tree_b_trunk': ('Cylinder', 'Trunk', (5.5, .3, -7), (.5, 2.2, .5)),
    'tree_b_crown': ('Sphere', 'Leaves', (5.5, 2, -7), (2, 2, 2)),
    'car': ('Box', 'Car', (3.8, .1, -3), (1.5, .7, .9)),
    'person': ('Cylinder', 'Person', (-.2, .5, -2), (.5, 1.4, .5)),
    'sun': ('Sphere', 'Sun', (0, 16, -12), (1.8, 1.8, 1.8)),
}
for name, (mesh, material, position, scale) in entities.items():
    entity = world[name]
    assert entity['name']['text'] == name, entity
    assert entity['mesh'] == mesh and entity['material'] == material, entity
    vector(entity['transform']['position'], position)
    vector(entity['transform']['scale'], scale)
    vector(entity['transform']['rotation'], (0, 0, 0))
for name, color, emissive in [('terrain', (.27,.55,.23), 0), ('house', (.72,.47,.30), 0),
    ('trunk', (.38,.20,.10), 0), ('leaves', (.15,.52,.18), 0), ('car', (.84,.12,.09), 0),
    ('person', (.25,.34,.82), 0), ('sun', (1,.88,.40), 1)]:
    vector(world['materials'][name]['base_color'], color)
    assert close(world['materials'][name]['emissive'], emissive)
camera = state('camera')
vector(camera['position'], (0, 3, 10))
vector(camera['velocity'], (0, 0, 0))
assert close(camera['yaw'], 0) and close(camera['pitch'], -.15)
assert state('image.width') == 320 and state('image.height') == 180
xid = x11('find')
tick()
first = state('world')
tick()
second = state('world')
for name in ('car', 'person'):
    assert first[name]['transform']['position'] != second[name]['transform']['position'], name
assert first['sun']['transform']['position'] != second['sun']['transform']['position']

# Hold the entire scene fixed while the material is edited at an update point.
execute('state.world.car.speed = 0.0; state.world.person.speed = 0.0; state.world.sun.speed = 0.0;')
tick()
before, ids_before = frame(True)

# Compare two controlled times with fixed camera and geometry. ID zero is sky;
# equal non-sun IDs locate an actual surface unaffected by the sun's movement.
original_time = state('world.time_of_day')
sun_before = state('world.sun.transform.position')
execute('state.world.time_of_day = 0.5;')
tick()
later, later_ids = frame(True)
sun_after = state('world.sun.transform.position')
assert sun_before != sun_after, 'time of day did not move the sun'
def direction(v):
    length = math.sqrt(sum(float(v[k]) ** 2 for k in ('x', 'y', 'z')))
    return tuple(float(v[k]) / length for k in ('x', 'y', 'z'))
assert any(abs(a - b) > 1e-4 for a, b in zip(direction(sun_before), direction(sun_after))), 'sun direction did not change'
sky = [i for i in range(len(ids_before)) if ids_before[i] == later_ids[i] == 0]
assert len({before[4*i:4*i+3] for i in sky}) > 1, 'day sky has no gradient'
assert any(before[4*i:4*i+3] != later[4*i:4*i+3] for i in sky), 'sky did not change with time'
surface_changes = [i for i, ident in enumerate(ids_before)
                   if 1 <= ident <= 8 and later_ids[i] == ident
                   and before[4*i:4*i+3] != later[4*i:4*i+3]]
assert surface_changes, 'time of day did not change lighting on any visible surface'
execute(f'state.world.time_of_day = {original_time!r};')
tick()
restored, restored_ids = frame(True)
assert restored == before and restored_ids == ids_before, 'restoring time did not restore the frozen frame'
displayed(before)
execute('state.world.materials.car.base_color.x = 0.05; state.world.materials.car.base_color.y = 0.95; state.world.materials.car.base_color.z = 0.95;')
tick()
after, ids_after = frame(True)
assert ids_before == ids_after, 'material edit changed visible geometry'
changed = [i for i in range(len(ids_before)) if before[4*i:4*i+3] != after[4*i:4*i+3]]
assert changed and all(ids_before[i] == 7 for i in changed), 'recolor must affect visible car pixels only'
displayed(after)

# A per-entity override must not recolor the other tree sharing its material.
tree = next(((name, ident) for name, ident in [('tree_a_crown', 4), ('tree_b_crown', 6)]
             if ident in ids_after), None)
assert tree is not None, 'no tree crown visible for instance material proof'
name, ident = tree
execute(f'state.world.{name}.material_override = Some(Material {{ base_color: math3d::Vec3 {{ x: 0.95, y: 0.05, z: 0.95 }}, emissive: 0.0 }});')
tick()
overridden, ids_override = frame(True)
assert ids_override == ids_after, 'instance override changed visible geometry'
tree_changes = [i for i in range(len(ids_after)) if after[4*i:4*i+3] != overridden[4*i:4*i+3]]
assert tree_changes and all(ids_after[i] == ident for i in tree_changes), 'instance override affected another entity'
displayed(overridden)

# Restore the same camera before every key, so opposite directions have independent baselines.
reset = ('state.camera.position.x = 0.0; state.camera.position.y = 3.0; state.camera.position.z = 10.0; '
         'state.camera.yaw = 0.0; state.camera.pitch = -0.15; '
         'state.camera.velocity.x = 0.0; state.camera.velocity.y = 0.0; state.camera.velocity.z = 0.0;')
for key, field, axis, sign in [('w','w','z',-1), ('s','s','z',1), ('a','a','x',-1), ('d','d','x',1),
                                ('r','r','y',1), ('f','f','y',-1), ('Left','left','yaw',-1),
                                ('Right','right','yaw',1), ('Up','up','pitch',1), ('Down','down','pitch',-1)]:
    execute(reset)
    tick()
    base_camera = state('camera')
    base_frame = frame()
    x11('key', xid, key, 'down')
    deadline = time.monotonic() + 8
    while True:
        tick()
        keys = state('keys')
        if keys[field]: break
        assert time.monotonic() < deadline, f'{key} down not delivered'
    moved = state('camera')
    old = base_camera[axis] if axis in ('yaw', 'pitch') else base_camera['position'][axis]
    new = moved[axis] if axis in ('yaw', 'pitch') else moved['position'][axis]
    assert (float(new) - float(old)) * sign > 0, (key, old, new)
    assert frame() != base_frame, f'{key} changed camera but not view'
    x11('key', xid, key, 'up')
    deadline = time.monotonic() + 8
    while True:
        tick()
        if not state('keys')[field]: break
        assert time.monotonic() < deadline, f'{key} up not delivered'
    execute('state.camera.velocity.x = 0.0; state.camera.velocity.y = 0.0; state.camera.velocity.z = 0.0;')
    released = state('camera')
    tick()
    assert state('camera') == released, f'{key} continued after release'

# Resize to an exact 2x scale and validate the submitted image at every native pixel.
x11('resize', xid, 640, 360)
deadline = time.monotonic() + 8
while True:
    tick()
    if state('window_width') == 640 and state('window_height') == 360: break
    assert time.monotonic() < deadline, 'resize not delivered'
accepted = state('frames')
while True:
    tick()
    if state('frames') > accepted: break
    assert time.monotonic() < deadline, 'no frame accepted after resize'
displayed(frame(), 2)

# Measure the default animated view at native drawable size, not the key-test
# camera, frozen scene, material edits, or resized 2x surface.
execute(reset + ' state.world.materials.car.base_color.x = 0.84; state.world.materials.car.base_color.y = 0.12; '
        'state.world.materials.car.base_color.z = 0.09; '
        f'state.world.{name}.material_override = None; '
        'state.world.car.speed = 0.45; state.world.person.speed = 0.8; state.world.sun.speed = 0.002; '
        'state.world.car.path.phase = 0.0; state.world.person.path.phase = 0.0; state.world.time_of_day = 0.25;')
x11('resize', xid, 320, 180)
deadline = time.monotonic() + 8
while True:
    tick()
    if state('window_width') == 320 and state('window_height') == 180: break
    assert time.monotonic() < deadline, 'native-size resize not delivered'
accepted = state('frames')
while True:
    tick()
    if state('frames') > accepted: break
    assert time.monotonic() < deadline, 'no default frame accepted after resize'
displayed(frame())

samples = []
timing = rpc('inspect', {'brief': True})['timing']
steps = timing['steps']
for i in range(13):
    if i == 3: measured_frames = state('frames')
    rpc('tick', {'count': 1})
    timing = rpc('inspect', {'brief': True})['timing']
    assert timing['steps'] == steps + 1, timing
    steps += 1
    elapsed = (timing['last_step_end_ns'] - timing['last_step_start_ns']) / 1e6
    assert elapsed >= 0
    if i >= 3: samples.append(elapsed)
presented_frames = state('frames') - measured_frames
assert presented_frames > 0, 'no frame accepted during timing'
accepted = state('frames')
deadline = time.monotonic() + 8
while True:
    tick()
    if state('frames') > accepted: break
    assert time.monotonic() < deadline, 'no default frame accepted after timing'
displayed(frame())
assert state('display_error') == 0
print(f'320x180 default-view step timing (host monotonic, 3 warmup, 10 samples, {presented_frames} accepted frames): median={statistics.median(samples):.3f}ms p95={sorted(samples)[math.ceil(.95*len(samples))-1]:.3f}ms max={max(samples):.3f}ms samples_ms={samples}', flush=True)
assert sorted(samples)[math.ceil(.95 * len(samples)) - 1] < 1000 / 30, '320x180 step p95 missed the 30fps budget'

x11('close', xid)
deadline = time.monotonic() + 8
while not state('closed'):
    tick()
    assert time.monotonic() < deadline, 'WM close not delivered'
x11('gone', xid)
assert state('display_error') == 0
print(f'PASS sandbox: 9 initial entities and materials; animated car/person/sun; 10 key down/up directions and views; {len(changed)} car-only recolored pixels; native frames at 1x and 2x; WM close', flush=True)
