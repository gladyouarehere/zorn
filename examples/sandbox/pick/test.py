#!/usr/bin/env python3
"""Exercise sandbox queue-accepted frame entries; this is not §8.8 presentation evidence."""
import atexit
from concurrent.futures import ThreadPoolExecutor
import json
import math
import os
import platform
import select
import signal
import socket
import subprocess
import sys
import time
from pathlib import Path

zorn, target, endpoint, oracle, xvfb, provider, tmp, frontend = sys.argv[1:]


def cli(*args):
    p = subprocess.run([zorn, '--json', *map(str, args)], capture_output=True, text=True, timeout=120)
    assert p.returncode == 0, (args, p.stdout, p.stderr)
    reply = json.loads(p.stdout)
    assert reply['ok'], reply
    return reply['result']


def rpc(method, params):
    with socket.socket(socket.AF_UNIX) as conn:
        conn.settimeout(120)
        conn.connect(endpoint)
        conn.sendall(json.dumps({'v': 1, 'id': 'pick-test', 'method': method, 'params': params}).encode() + b'\n')
        with conn.makefile('rb') as stream:
            reply = json.loads(stream.readline())
    assert reply['ok'], reply
    return reply['result']


class Picker:
    def __init__(self):
        self.proc = subprocess.Popen([frontend, endpoint], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                     stderr=subprocess.PIPE, text=True, bufsize=1)
        pickers.append(self)
        ready = self.read()
        assert ready == {'ready': True}, ready

    def read(self):
        assert select.select([self.proc.stdout], [], [], 120)[0], 'picker response timed out'
        line = self.proc.stdout.readline()
        assert line, ('picker closed', self.proc.poll(), self.proc.stderr.read())
        return json.loads(line)

    def request(self, line):
        self.proc.stdin.write(line + '\n')
        self.proc.stdin.flush()
        return self.read()

    def close(self):
        self.proc.stdin.close()
        assert self.proc.wait(timeout=30) == 0, self.proc.stderr.read()
        self.proc.stdout.close()
        self.proc.stderr.close()
        pickers.remove(self)


pickers = []


def cleanup_pickers():
    for picker in pickers:
        if picker.proc.poll() is None:
            picker.proc.kill()
        picker.proc.wait()


atexit.register(cleanup_pickers)


def request(frame, x, y):
    return json.dumps({'frame': frame, 'x': x, 'y': y}, separators=(',', ':'))


def picked(picker, line, frame, width, height, entity):
    reply = picker.request(line)
    assert reply['ok'], reply
    result = reply['result']['value']
    assert (result['status'], result['accepted_frame'], result['width'], result['height'],
            result['object']['entity']) == ('Ready', frame, width, height, entity), result
    return result


ENTITIES = ('Sky', 'Terrain', 'House', 'TreeATrunk', 'TreeACrown', 'TreeBTrunk',
            'TreeBCrown', 'Car', 'Person', 'Sun')


def measured_picks(picker, frame, values, width, height):
    visible = sorted(set(values))
    assert len(visible) >= 2, visible
    positions = [values.index(ident) for ident in visible]
    for i in range(0, len(values), max(1, len(values) // 50)):
        if i not in positions:
            positions.append(i)
        if len(positions) >= 40:
            break
    assert len(positions) >= 40 and len(set(positions)) >= 40
    lines = [(request(frame, i % width, i // width), ENTITIES[values[i]]) for i in positions]
    for line, entity in lines[:3]:
        picked(picker, line, frame, width, height, entity)
    samples = []
    for line, entity in lines:
        start = time.perf_counter_ns()
        picked(picker, line, frame, width, height, entity)
        samples.append((time.perf_counter_ns() - start) / 1_000_000)
    p95 = sorted(samples)[math.ceil(len(samples) * 0.95) - 1]
    print(f'pick {width}x{height}: samples_ms={[round(ms, 3) for ms in samples]} '
          f'p95_ms={p95:.3f} distinct_ids={visible}', flush=True)
    assert p95 < 50, (width, height, p95)
    return lines

def state(path, **page):
    return rpc('state', {'path': path, **page})['value']


def call(entry, *args):
    return cli('call', target, entry, *args)['value']


def tick(count=1):
    cli('tick', target, count)


def execute(source):
    cli('exec', target, source)


def contents(chunk):
    return bytes(chunk['bytes'][:chunk['length']])


def text(chunk):
    return contents(chunk).decode('utf-8')


def ids(width, height):
    values = []
    for offset in range(0, width * height, 4096):
        values.extend(state('image.ids', offset=offset, limit=min(4096, width * height - offset)))
    assert len(values) == width * height
    return values


def pixels():
    parts = []
    total = 320 * 180 * 4
    for offset in range(0, total, 16384):
        value = state('image.rgba', offset=offset, limit=min(16384, total - offset))
        parts.append(bytes.fromhex(value['hex']))
    return b''.join(parts)


picker = Picker()


def pick(frame, x, y):
    reply = picker.request(request(frame, x, y))
    assert reply['ok'], reply
    return reply['result']['value']


def at(frame, values, width, ident, expected, name, entity_path, shared_path, producer):
    i = values.index(ident)
    result = pick(frame, i % width, i // width)
    assert result['status'] == 'Ready' and result['accepted_frame'] == frame, result
    assert result['object']['entity'] == expected, result
    assert text(result['name']) == name, result
    assert text(result['entity_path']) == entity_path, result
    assert text(result['shared_path']) == shared_path, result
    assert text(result['producer']) == producer, result
    return result


assert pick(0, 0, 0)['status'] == 'NoFrame'
tick()
frame = state('frames')
assert frame > 0
xid = subprocess.check_output([oracle, xvfb, 'find'], text=True, timeout=8).strip()
image = Path(tmp) / 'frame.rgba'
image.write_bytes(pixels())
subprocess.run([oracle, xvfb, 'match', xid, str(image), '1'], check=True, timeout=8)
values = ids(320, 180)
listing = call('visible', frame)
assert listing['status'] == 'Ready'
for ident, region in enumerate(listing['regions']):
    indices = [i for i, value in enumerate(values) if value == ident]
    assert region['visible'] == bool(indices), (ident, region)
    if indices:
        xs = [i % 320 for i in indices]
        ys = [i // 320 for i in indices]
        assert (region['x'], region['y'], region['width'], region['height']) == (
            min(xs), min(ys), max(xs) - min(xs) + 1, max(ys) - min(ys) + 1), (ident, region)

car = at(frame, values, 320, 7, 'Car', 'car', 'state.world.car', 'state.world.materials.car.base_color', 'surface')
assert car['object']['instance_color'] and text(car['instance_path']) == 'state.world.car.material_override'
car_index = values.index(7)
assert call('pick', frame, car_index % 320, car_index // 320) == car
at(frame, values, 320, 8, 'Person', 'person', 'state.world.person', 'state.world.materials.person.base_color', 'surface')
at(frame, values, 320, 2, 'House', 'house', 'state.world.house', 'state.world.materials.house.base_color', 'surface')
at(frame, values, 320, 0, 'Sky', 'sky', '', '', 'draw_world')
trunk_id = next(i for i in (3, 5) if i in values)
trunk_name = 'tree_a_trunk' if trunk_id == 3 else 'tree_b_trunk'
trunk = at(frame, values, 320, trunk_id, 'TreeATrunk' if trunk_id == 3 else 'TreeBTrunk', trunk_name,
           'state.world.' + trunk_name, 'state.world.materials.trunk.base_color', 'surface')

cpu = next((line.split(':', 1)[1].strip() for line in Path('/proc/cpuinfo').read_text().splitlines()
            if line.startswith('model name')), platform.processor())
print(f'pick profile: debug Rust frontend; host={os.environ.get("ZORN_HOST", "checkout default")}; '
      f'C compiler={os.environ.get("CC", "cc")}; {platform.platform()}; CPU={cpu}; '
      'paused sandbox on Xvfb; warm verified unit; monotonic timer immediately before request write '
      'through JSON decoding and result/ID validation', flush=True)
small_lines = measured_picks(picker, frame, values, 320, 180)

# Invalid requests are rejected independently of the last valid invocation.
for bad in ('{"frame":1,"frame":2,"x":0,"y":0}', '{"frame":1,"x":0.0,"y":0}',
            '{"frame":-1,"x":0,"y":0}', '{"frame":1,"x":9223372036854775808,"y":0}',
            '{"frame":1,"x":0,"y":0,"extra":1}'):
    reply = picker.request(bad)
    assert not reply['ok'] and reply['error']['code'] in ('E_BAD_REQUEST', 'E_CALL_ARG'), reply

# The same prepared executable observes current state, not a cached pick result.
assert pick(frame, car_index % 320, car_index // 320)['object']['shared_color']
execute('state.pick_objects[7].shared_color = false;')
assert not pick(frame, car_index % 320, car_index // 320)['object']['shared_color']
execute('state.pick_objects[7].shared_color = true;')
assert pick(frame, car_index % 320, car_index // 320)['object']['shared_color']

# Two independent frontend connections must never mix their arguments or results.
other = Picker()
def check_batch(front, lines):
    for line, entity in lines:
        picked(front, line, frame, 320, 180, entity)
with ThreadPoolExecutor(max_workers=2) as pool:
    first = pool.submit(check_batch, picker, small_lines[:12])
    second = pool.submit(check_batch, other, list(reversed(small_lines[-12:])))
    first.result()
    second.result()
other.close()
assert trunk['object']['instance_color'] and trunk['object']['shared_color']
assert pick(frame, -1, 0)['status'] == 'Outside'
assert pick(frame, 320, 0)['status'] == 'Outside'
assert pick(frame + 1, 0, 0)['status'] == 'Stale'

# The shared material stops owning a color when an instance override is rendered.
trunk_index = values.index(trunk_id)
execute('state.world.car.material_override = Some(material(1.0, 0.0, 0.0, 0.0)); '
        f'state.world.{trunk_name}.material_override = Some(material(0.0, 0.0, 1.0, 0.0));')
assert pick(frame, car_index % 320, car_index // 320) == car
assert pick(frame, trunk_index % 320, trunk_index // 320) == trunk
tick()
frame = state('frames')
values = ids(320, 180)
car_index, trunk_index = values.index(7), values.index(trunk_id)
overridden_car = at(frame, values, 320, 7, 'Car', 'car', 'state.world.car', '', 'surface')
overridden_trunk = at(frame, values, 320, trunk_id, trunk['object']['entity'], trunk_name,
                      'state.world.' + trunk_name, '', 'surface')
for obj in (overridden_car, overridden_trunk):
    assert obj['object']['override_active'] and obj['object']['instance_color']
    assert not obj['object']['shared_color']
listing = call('visible', frame)
assert not listing['objects'][7]['shared_color'] and not listing['objects'][trunk_id]['shared_color']

execute('state.world.car.material_override = None; '
        f'state.world.{trunk_name}.material_override = None;')
assert pick(frame, car_index % 320, car_index // 320) == overridden_car
assert pick(frame, trunk_index % 320, trunk_index // 320) == overridden_trunk
tick()
frame = state('frames')
values = ids(320, 180)
for ident, expected, name, shared in (
    (7, 'Car', 'car', 'car'),
    (trunk_id, trunk['object']['entity'], trunk_name, 'trunk'),
):
    restored = at(frame, values, 320, ident, expected, name, 'state.world.' + name,
                  'state.world.materials.' + shared + '.base_color', 'surface')
    assert restored['object']['shared_color'] and not restored['object']['override_active']

# Names are snapshots of accepted frames, including a UTF-8 character split across pages.
before_motion = state('world.car.transform.position')
name = 'a' * 127 + '🙂' + 'b' * 25
execute('state.world.car.name = string_from(' + json.dumps(name, ensure_ascii=False) + ');')
old = at(frame, values, 320, 7, 'Car', 'car', 'state.world.car', 'state.world.materials.car.base_color', 'surface')
assert text(old['name']) == 'car'
tick()
assert state('world.car.transform.position') != before_motion, 'car did not move between accepted frames'
assert pick(frame, 0, 0)['status'] == 'Stale'
frame = state('frames')
values = ids(320, 180)
i = values.index(7)
first = pick(frame, i % 320, i // 320)['name']
second = call('pick_name', frame, 7, first['length'])
assert (contents(first) + contents(second)).decode('utf-8') == name
assert first['total'] == len(name.encode('utf-8')) and second['total'] == first['total']
assert call('pick_name', frame, 7, first['total'] + 1)['status'] == 'Outside'

# Make the person cover the car. A point previously on the car must now pick the nearer person.
execute('state.world.car.speed = 0.0; state.world.person.speed = 0.0; '
        'state.world.car.path.radius = 0.0; state.world.person.path.radius = 0.0; '
        'state.world.car.path.center.x = 1.8; state.world.car.path.center.z = -3.0; '
        'state.world.person.path.center.x = 1.8; state.world.person.path.center.z = -1.0; '
        'state.world.person.transform.position.y = 0.1; '
        'state.world.person.transform.scale = vec(4.0, 4.0, 4.0);')
tick()
frame = state('frames')
covered = ids(320, 180)
point = next(i for i, (before, after) in enumerate(zip(values, covered)) if before == 7 and after == 8)
assert pick(frame, point % 320, point // 320)['object']['entity'] == 'Person'

# Look directly at the sun to exercise its distinct producer binding.
execute('state.world.time_of_day = 0.25; state.world.sun.speed = 0.0; '
        'state.camera.position = vec(0.0, 16.0, 10.0); state.camera.yaw = 0.0; state.camera.pitch = 0.0; '
        'state.camera.velocity = vec(0.0, 0.0, 0.0);')
tick()
frame = state('frames')
sun_values = ids(320, 180)
sun = at(frame, sun_values, 320, 9, 'Sun', 'sun', 'state.world.sun', 'state.world.materials.sun.base_color', 'surface')
assert sun['object']['brightness_producer'] == 'Surface'

# Render at the requested larger framebuffer size, independently of window scaling.
execute('state.render_width = 1280; state.render_height = 720;')
tick()
frame = state('frames')
listing = call('visible', frame)
assert (listing['width'], listing['height']) == (1280, 720)
large_values = ids(1280, 720)
measured_picks(picker, frame, large_values, 1280, 720)
assert state(f'image.ids[{360 * 1280 + 640}]') == 9
assert pick(frame, 640, 360)['object']['entity'] == 'Sun'
assert pick(frame, 1279, 719)['status'] == 'Ready'
assert pick(frame, 1280, 0)['status'] == 'Outside'

execute('state.render_width = 320; state.render_height = 180;')
tick()

# A successful enqueue is not proof of display; keep the last accepted snapshot on EAGAIN.
children = subprocess.check_output(['pgrep', '-P', provider], text=True).split()
assert children, 'window provider child missing'
child = int(children[0])
os.kill(child, signal.SIGSTOP)
try:
    tick(40)
    retained = state('frames')
    execute('state.world.car.name = string_from("not accepted");')
    tick()
    assert state('frames') == retained, 'provider did not apply backpressure'
    assert call('pick_name', retained, 7, 0)['total'] == len(name.encode('utf-8'))
finally:
    os.kill(child, signal.SIGCONT)

subprocess.run([oracle, xvfb, 'close', xid], check=True, timeout=8)
for _ in range(20):
    tick()
    if state('closed'):
        break
assert state('closed'), 'window close was not delivered'
assert pick(state('frames'), 0, 0)['status'] == 'Closed'
picker.close()

print('PASS sandbox accepted-frame picks: depth IDs, regions, scopes, stale frames, UTF-8 names, occlusion, 320x180/1280x720 and EAGAIN')
