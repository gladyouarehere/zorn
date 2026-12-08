#!/usr/bin/env python3
"""Exercise the trusted sandbox frontend against its real host and window provider."""
import json
import math
import select
import subprocess
import sys
import time
from pathlib import Path

zorn, frontend, project = sys.argv[1:]
proc = subprocess.Popen([frontend, zorn, project], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                        stderr=subprocess.PIPE, text=True, bufsize=1)


def read():
    assert select.select([proc.stdout], [], [], 90)[0], 'observation frontend timed out'
    line = proc.stdout.readline()
    assert line, ('observation frontend exited', proc.poll(), proc.stderr.read())
    return json.loads(line)


def request(op, **fields):
    proc.stdin.write(json.dumps({'op': op, **fields}, separators=(',', ':')) + '\n')
    proc.stdin.flush()
    return read()


def result(op, **fields):
    reply = request(op, **fields)
    assert reply['ok'], reply
    return reply['result']


def cli(*args):
    child = subprocess.run([zorn, '--json', *args], capture_output=True, text=True, timeout=90)
    assert child.returncode == 0, (args, child.stdout, child.stderr)
    reply = json.loads(child.stdout)
    assert reply['ok'], reply
    return reply['result']


def next_frame(previous=None, size=None):
    for _ in range(80):
        result('tick', count=1)
        time.sleep(0.025)
        frame = result('frame')
        if (frame['status'] == 'ok' and (previous is None or frame['frame']['present'] > previous)
                and (size is None or frame['framebuffer'] == list(size))):
            return frame
    raise AssertionError(('no confirmed fresh frame', previous, size))


def visible(frame):
    value = result('visible', base=frame['base'], frame=frame['frame'])
    assert value['status'] == 'ok', value
    return {entry['object']['id']: entry for entry in value['objects']}


def pick(frame, point):
    return result('pick', base=frame['base'], frame=frame['frame'], at=point)


def locate(frame, point, role):
    selection = {'schema': 'zorn.observation-edit/v1', 'base': frame['base'],
                 'frame': frame['frame'], 'select': {'at': point, 'role': role}}
    located = result('locate', request=selection)
    assert located['status'] == 'ok', located
    return selection, located


def edit(selection, located, scope, value):
    return request('edit', request={**selection, 'scope': scope, 'guard': located['guard'],
                                    'change': {'value': value}})


def timing(frame):
    width, height = frame['framebuffer']
    points = [{'x': (i * 97) % width, 'y': (i * 53) % height} for i in range(40)]
    for point in points[:3]:
        assert pick(frame, point)['status'] == 'ok'
    samples = []
    for point in points:
        start = time.perf_counter_ns()
        assert pick(frame, point)['status'] == 'ok'
        samples.append((time.perf_counter_ns() - start) / 1_000_000)
    p95 = sorted(samples)[math.ceil(len(samples) * 0.95) - 1]
    print(f'confirmed pick {width}x{height}: p95_ms={p95:.3f}', flush=True)
    assert p95 < 50, (width, height, p95)


try:
    ready = read()
    assert ready['ready'], ready
    oversized = request('pause', junk='x' * ((1 << 20) + 4096))
    assert not oversized['ok'] and oversized['error']['code'] == 'E_BAD_REQUEST', oversized
    proc.stdin.buffer.write(b'\xff\n')
    proc.stdin.flush()
    invalid = read()
    assert not invalid['ok'] and invalid['error']['code'] == 'E_BAD_REQUEST', invalid
    result('pause')
    frame = next_frame(size=(320, 180))
    objects = visible(frame)
    foreign = {**frame['frame'], 'window': 'not-authorized'}
    denied = request('pick', base=frame['base'], frame=foreign, at={'x': 0, 'y': 0})
    assert not denied['ok'] and denied['error']['code'] == 'E_NAVIGATION_DENIED', denied
    denied = request('locate', request={'schema': 'zorn.observation-edit/v1', 'base': frame['base'],
                                       'frame': foreign, 'select': {'at': {'x': 0, 'y': 0}, 'role': 'background'}})
    assert not denied['ok'] and denied['error']['code'] == 'E_NAVIGATION_DENIED', denied
    for ident, name in [(0, 'sky'), (2, 'house'), (7, 'car'), (8, 'person')]:
        assert ident in objects, (ident, objects.keys())
        picked = pick(frame, objects[ident]['point'])
        assert picked['status'] == 'ok' and picked['object']['id'] == ident
        assert picked['object']['name'] == name, picked
    trunk = next(ident for ident in (3, 5) if ident in objects)
    assert pick(frame, objects[trunk]['point'])['object']['mesh'] == 'Cylinder'
    assert pick(frame, objects[0]['point'])['object']['roles'][0]['owner']['function']['name'] == 'draw_world'
    timing(frame)

    selection, located = locate(frame, objects[7]['point'], 'override')
    assert located['scope'] == 'instance' and located['current']['path'] == 'world.car.material_override', located
    override = {'some': {'base_color': {'x': 0.25, 'y': 0.5, 'z': 0.75}, 'emissive': 0.0}}
    changed = edit(selection, located, 'instance', override)
    assert changed['ok'] and changed['result']['scope'] == 'instance', changed
    assert cli('state', 'sandbox', '--path', 'world.car.material_override')['value'] == override
    before_motion = cli('state', 'sandbox', '--path', 'world.car.transform.position')['value']

    previous = frame
    frame = next_frame(previous['frame']['present'], size=(320, 180))
    assert cli('state', 'sandbox', '--path', 'world.car.transform.position')['value'] != before_motion
    assert pick(previous, objects[7]['point'])['status'] == 'frame_missed'
    stale_edit = edit(selection, located, 'instance', None)
    assert not stale_edit['ok'] and stale_edit['error']['code'] == 'E_NAVIGATION_STALE_SELECTION', stale_edit
    assert stale_edit['error']['details']['reason'] == 'frame', stale_edit
    assert cli('state', 'sandbox', '--path', 'world.car.material_override')['value'] == override

    objects = visible(frame)
    trunk = next(ident for ident in (3, 5) if ident in objects)
    _, instance = locate(frame, objects[trunk]['point'], 'override')
    selection, shared = locate(frame, objects[trunk]['point'], 'material')
    assert instance['scope'] == 'instance' and shared['scope'] == 'shared_asset', (instance, shared)
    assert shared['current']['path'] == 'world.materials.trunk.base_color', shared
    color = {'x': 0.125, 'y': 0.25, 'z': 0.5}
    changed = edit(selection, shared, 'shared_asset', color)
    assert changed['ok'] and changed['result']['scope'] == 'shared_asset', changed
    assert cli('state', 'sandbox', '--path', 'world.materials.trunk.base_color')['value'] == color

    bounds = objects[7]['region']
    car_points = []
    for y in range(bounds['y'], bounds['y'] + bounds['height'], 2):
        for x in range(bounds['x'], bounds['x'] + bounds['width'], 2):
            point = {'x': x, 'y': y}
            if pick(frame, point)['object']['id'] == 7:
                car_points.append(point)
    assert car_points
    cli('exec', 'sandbox', 'state.world.car.speed = 0.0; state.world.person.speed = 0.0; '
        'state.world.car.path.radius = 0.0; state.world.person.path.radius = 0.0; '
        'state.world.car.path.center.x = 1.8; state.world.car.path.center.z = -3.0; '
        'state.world.person.path.center.x = 1.8; state.world.person.path.center.z = -1.0; '
        'state.world.person.transform.position.y = 0.1; '
        'state.world.person.transform.scale = vec(4.0, 4.0, 4.0);')
    frame = next_frame(frame['frame']['present'], size=(320, 180))
    assert any(pick(frame, point)['object']['id'] == 8 for point in car_points)

    cli('exec', 'sandbox', 'state.world.time_of_day = 0.25; state.world.sun.speed = 0.0; '
        'state.camera.position = vec(0.0, 16.0, 10.0); state.camera.yaw = 0.0; '
        'state.camera.pitch = 0.0; state.camera.velocity = vec(0.0, 0.0, 0.0);')
    frame = next_frame(frame['frame']['present'], size=(320, 180))
    sun = visible(frame)[9]
    _, producer = locate(frame, sun['point'], 'brightness')
    assert producer['scope'] == 'producer' and producer['target']['owner']['function']['name'] == 'surface', producer

    cli('exec', 'sandbox', 'state.render_width = 1280; state.render_height = 720;')
    frame = next_frame(frame['frame']['present'], size=(1280, 720))
    sun = visible(frame)[9]
    timing(frame)
    assert pick(frame, {'x': 1280, 'y': 0})['status'] == 'outside'
    selection, producer = locate(frame, sun['point'], 'brightness')
    patch = (Path(project).parent / 'edits' / '03-sun.patch.zorn').read_text().replace(
        '{{ir_hash}}', frame['base']['ir_hash'])
    changed = request('edit', request={**selection, 'scope': 'producer', 'guard': producer['guard'],
                                       'change': {'patch': patch}})
    assert changed['ok'] and changed['result']['scope'] == 'producer' and changed['result']['source_changed'], changed
    untrusted = request('frame')
    assert not untrusted['ok'] and untrusted['error']['code'] == 'E_NAVIGATION_STALE_BASE', untrusted
    print('PASS sandbox confirmed-frame frontend and guarded edits', flush=True)
finally:
    proc.stdin.close()
    try:
        code = proc.wait(timeout=30)
    except subprocess.TimeoutExpired:
        proc.kill()
        proc.wait()
        raise
    if code:
        detail = ('observation frontend failed', code, proc.stderr.read())
        if sys.exc_info()[0] is None:
            raise AssertionError(detail)
        print(detail, file=sys.stderr)
