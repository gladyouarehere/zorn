#!/usr/bin/env python3
"""Apply the scripted edits to a running sandbox and observe its X11 drawable."""
import argparse
import json
import math
import os
from pathlib import Path
import re
import socket
import struct
import subprocess
import sys
import threading
import time
from collections import deque

ROOT = Path(__file__).resolve().parents[2]
EDITS = ROOT / 'examples/sandbox/edits'
NAMES = ['01-car.exec.zorn', '02-shirt.exec.zorn', '03-sun.patch.zorn',
         '04-cube.patch.zorn', '05-rain.patch.zorn', '06-moon.patch.zorn',
         '07-camera.patch.zorn', '08-shading.patch.zorn', '09-broken.patch.zorn']
PIXELS = 320 * 180


def gaps(stamps, start, end):
    if start > end or any(b <= a for a, b in zip(stamps, stamps[1:])):
        raise ValueError('invalid or non-monotonic frame timestamps')
    if len(stamps) < 2 or stamps[0] > start or stamps[-1] < end:
        raise ValueError('provider frames do not bracket edit')
    values = sorted(b-a for a, b in zip(stamps, stamps[1:]) if b >= start and a <= end)
    if not values:
        raise ValueError('no provider frame intervals around edit')
    return {name: values[math.ceil(q * len(values)) - 1] for name, q in
            [('p50_ns', .5), ('p95_ns', .95), ('max_ns', 1)]} | {'intervals': len(values)}


def features(rgb):
    if len(rgb) != PIXELS * 3:
        raise ValueError(f'expected {PIXELS * 3} RGB bytes, got {len(rgb)}')
    counts = dict(red=0, magenta=0, cyan=0, rain=0, splash=0, moon=0)
    luminance = red_x = red_y = 0
    colored = {'cyan': [], 'rain': [], 'splash': [], 'moon': []}
    for i, (r, g, b) in enumerate(zip(rgb[0::3], rgb[1::3], rgb[2::3])):
        red = 45 <= i // 320 < 175 and r > 20 and g == 0 and b == 0
        counts['red'] += red
        if red:
            red_x += i % 320
            red_y += i // 320
        counts['magenta'] += 45 <= i // 320 < 175 and r > 20 and b > 20 and g == 0 and abs(r-b) <= 2
        cyan = g > 20 and b > 20 and r == 0 and abs(g-b) <= 2
        rain = b > 35 and abs(10*r - b) <= 15 and abs(20*g - 9*b) <= 20
        splash = b > 35 and abs(10*r - 7*b) <= 15 and abs(5*g - 4*b) <= 10
        moon = r > 35 and abs(r-g) <= 1 and abs(10*b - 6*r) < 15
        for key, match in (('cyan', cyan), ('rain', rain), ('splash', splash), ('moon', moon)):
            if match:
                counts[key] += 1
                colored[key].append((i % 320, i // 320))
        luminance += r + g + b
    counts['luminance'] = luminance
    counts['red_centroid'] = [red_x / counts['red'], red_y / counts['red']] if counts['red'] else None
    for key, points in colored.items():
        counts[key + '_bounds'] = ([min(x for x, y in points), min(y for x, y in points),
                                   max(x for x, y in points), max(y for x, y in points)] if points else None)
    rain_points = set(colored['rain'])
    counts['rain_vertical'] = sum((x, y+1) in rain_points and (x, y+2) in rain_points for x, y in rain_points)
    counts['rain_horizontal'] = sum((x+1, y) in rain_points and (x+2, y) in rain_points for x, y in rain_points)
    return counts


def changed(a, b):
    if len(a) != len(b) or len(a) != PIXELS * 3:
        raise ValueError('invalid RGB image')
    return sum(a[i:i+3] != b[i:i+3] for i in range(0, len(a), 3))


def terrain_change(first, baseline, after):
    if any(len(image) != PIXELS * 3 for image in (first, baseline, after)):
        raise ValueError('invalid RGB image')
    count = delta = 0
    for i in range(0, len(first), 3):
        a, b, c = first[i:i+3], baseline[i:i+3], after[i:i+3]
        green = lambda p: p[1] > 20 and p[1] * 4 > p[0] * 5 and p[1] * 10 > p[2] * 11
        if green(a) and green(b) and green(c) and max(abs(x-y) for x, y in zip(a, b)) <= 2:
            d = sum(c) - sum(b)
            if abs(d) > 6:
                count += 1
                delta += d
    return count, delta


def unchanged_green(before, after):
    if len(before) != PIXELS * 3 or len(after) != PIXELS * 3:
        raise ValueError('invalid RGB image')
    return sum(before[i:i+3] == after[i:i+3] and before[i+1] > 20 and
               before[i+1] * 4 > before[i] * 5 and before[i+1] * 10 > before[i+2] * 11
               for i in range(0, len(before), 3))


def moon_projection(phase, yaw, pitch):
    x, y, z = 8 * math.sin(phase), 3, -8 * math.cos(phase)
    vx = math.cos(yaw) * x + math.sin(yaw) * z
    vz = -math.sin(yaw) * x + math.cos(yaw) * z
    vy = math.cos(pitch) * y - math.sin(pitch) * vz
    vz = math.sin(pitch) * y + math.cos(pitch) * vz
    if vz >= -3:
        return None
    return 160 + 90 * vx / -vz, 90 - 90 * vy / -vz


def substitute(text, inspect):
    hashes = {v['name']: k for k, v in inspect['manifest']['types'].items()}
    text = text.replace('{{ir_hash}}', inspect['ir_hash'])
    text = re.sub(r'\{\{type_hash:([^{}]+)\}\}', lambda m: hashes[m.group(1)], text)
    if '{{' in text or '}}' in text:
        raise ValueError('unresolved patch template')
    return text


def run_command(args, timeout=120):
    try:
        p = subprocess.run(list(map(str, args)), capture_output=True, text=True, timeout=timeout)
    except subprocess.TimeoutExpired as e:
        raise RuntimeError(f'command timed out: {args}: {e}') from e
    return p


class TimingProxy:
    def __init__(self, path, endpoint):
        self.path, self.endpoint = path, endpoint
        self.done = threading.Event()
        self.error = None
        self.ready_ns = self.submit_ns = self.reply_ns = None
        self.connections = []

    def __enter__(self):
        self.server = socket.socket(socket.AF_UNIX)
        self.server.bind(str(self.path))
        os.chmod(self.path, 0o600)
        self.server.listen(1)
        self.server.settimeout(.2)
        self.thread = threading.Thread(target=self.serve, daemon=True)
        self.thread.start()
        return self

    def serve(self):
        try:
            while not self.done.is_set():
                try:
                    client, _ = self.server.accept()
                    break
                except socket.timeout:
                    continue
            else:
                return
            self.connections.append(client)
            with client, socket.socket(socket.AF_UNIX) as host:
                self.connections.append(host)
                host.connect(self.endpoint)
                with client.makefile('rb') as requests, host.makefile('rb') as replies:
                    while not self.done.is_set():
                        line = requests.readline()
                        if not line:
                            break
                        method = json.loads(line)['method']
                        sent = time.monotonic_ns()
                        host.sendall(line)
                        reply = replies.readline()
                        received = time.monotonic_ns()
                        if not reply:
                            raise RuntimeError(f'host closed during {method}')
                        client.sendall(reply)
                        if method in ('inspect', 'source'):
                            self.ready_ns = time.monotonic_ns()
                        elif method in ('patch', 'exec'):
                            self.submit_ns, self.reply_ns = sent, received
        except Exception as e:
            if not self.done.is_set():
                self.error = e

    def __exit__(self, exc_type, exc, tb):
        self.done.set()
        self.thread.join(1)
        if self.thread.is_alive():
            for conn in self.connections:
                try:
                    conn.shutdown(socket.SHUT_RDWR)
                except OSError:
                    pass
            self.thread.join(5)
        self.server.close()
        self.path.unlink(missing_ok=True)
        if exc_type is None and (self.error or self.thread.is_alive()):
            raise RuntimeError(f'timing proxy failed: {self.error or "did not stop"}')

    def timing(self):
        if self.ready_ns is None or self.submit_ns is None or self.reply_ns is None:
            return {}
        return {
            'verify_and_build_ns': self.submit_ns - self.ready_ns,
            'submit_ns': self.submit_ns,
            'submit_to_reply_ns': self.reply_ns - self.submit_ns,
            'submit_reply_ns': self.reply_ns,
            'timing_note': ('verify_and_build includes local verification, code generation and compilation; '
                            'submit_to_reply bounds the update-point service time and includes transport and queueing'),
        }


class Driver:
    def __init__(self, args):
        self.a = args
        self.tmp = Path(args.tmp)
        self.xid = None
        self.samples = deque(maxlen=400)
        self.stop_event = threading.Event()
        self.error = None

    def cli(self, *args, allow_failure=False):
        p = run_command([self.a.zorn, '--json', *args])
        try:
            data = json.loads(p.stdout)
        except ValueError as e:
            raise RuntimeError(f'zorn returned invalid JSON ({p.returncode}): {p.stdout} {p.stderr}') from e
        if not allow_failure and (p.returncode or not data.get('ok')):
            raise RuntimeError(f'zorn failed ({p.returncode}): {data} {p.stderr}')
        return p.returncode, data

    def edit(self, command):
        with TimingProxy(self.tmp / 'timing.sock', self.a.endpoint) as proxy:
            rc, result = self.cli(command[0], proxy.path, *command[2:], allow_failure=True)
        return rc, result, proxy.timing()

    def inspect(self):
        return self.cli('inspect', self.a.endpoint)[1]['result']

    def state(self, path):
        return self.cli('state', self.a.endpoint, '--path', path)[1]['result']['value']

    def x11(self, *args):
        p = run_command([self.a.oracle, self.a.xvfb_pid, *args], timeout=10)
        if p.returncode:
            raise RuntimeError(f'X11 oracle failed: {p.stdout} {p.stderr}')
        return p.stdout.strip()

    def alive(self):
        os.kill(self.a.pid, 0)
        if self.x11('find') != self.xid:
            raise RuntimeError('sandbox window changed')

    def observe(self):
        path = self.tmp / 'showcase-capture.rgb'
        try:
            while not self.stop_event.is_set():
                stamp = int(self.x11('capture', self.xid, path))
                rgb = path.read_bytes()
                self.samples.append((stamp, features(rgb), rgb))
                self.stop_event.wait(.04)
        except Exception as e:
            self.error = str(e)

    def wait_sample(self, after, predicate, timeout=15):
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            if self.error:
                raise RuntimeError(f'observation failed: {self.error}')
            for stamp, f, image in list(self.samples):
                if stamp >= after and predicate(f, image):
                    return stamp, f, image
            time.sleep(.04)
        raise RuntimeError('requested pixel effect not observed before deadline')

    def frames(self):
        records = []
        with open(self.a.trace) as f:
            for line in f:
                try:
                    r = json.loads(line)
                except json.JSONDecodeError:
                    continue  # the provider may be writing its final line
                if r.get('stage') == 'window_frame':
                    if r.get('width') != 320 or r.get('height') != 180:
                        raise ValueError('unexpected provider frame dimensions')
                    records.append(r['present_ns'])
        return records

    def bracket(self, start, end):
        deadline = time.monotonic() + 10
        while time.monotonic() < deadline:
            stamps = self.frames()
            if stamps and stamps[-1] >= end:
                return gaps(stamps, start, end)
            time.sleep(.05)
        raise RuntimeError('provider trace did not advance beyond edit')

    def moon_follows_camera(self):
        before = self.state('camera.position')
        self.x11('key', self.xid, 'd', 'down')
        time.sleep(1)
        self.x11('key', self.xid, 'd', 'up')
        time.sleep(.2)
        camera = self.state('camera')
        if abs(camera['position']['x'] - before['x']) < 2:
            raise RuntimeError('camera did not move far enough to test moon tracking')
        deadline = time.monotonic() + 18
        evidence = None
        while time.monotonic() < deadline and evidence is None:
            sampled_after = time.monotonic_ns()
            phase = self.state('world.car.path.phase')
            camera = self.state('camera')
            expected = moon_projection(phase, camera['yaw'], camera['pitch'])
            if expected and 20 < expected[0] < 300 and 20 < expected[1] < 160:
                time.sleep(.15)
                for observed, features_, _ in list(self.samples):
                    bounds = features_['moon_bounds']
                    if (observed >= sampled_after and bounds and features_['moon'] > 3 and
                            bounds[0] - 12 <= expected[0] <= bounds[2] + 12 and
                            bounds[1] - 12 <= expected[1] <= bounds[3] + 12):
                        evidence = {'camera_before': before, 'camera_after': camera['position'],
                                    'phase': phase, 'expected_center': expected,
                                    'observed_bounds': bounds, 'observed_ns': observed}
                        break
            else:
                time.sleep(.1)
        self.x11('key', self.xid, 'a', 'down')
        time.sleep(1)
        self.x11('key', self.xid, 'a', 'up')
        if evidence is None:
            raise RuntimeError('moon pixels did not follow the translated camera')
        return evidence

    def run(self, report):
        self.tmp.mkdir(parents=True, exist_ok=True)
        with socket.socket(socket.AF_UNIX) as conn:
            conn.settimeout(5)
            conn.connect(self.a.endpoint)
            peer_pid, _, _ = struct.unpack('3i', conn.getsockopt(socket.SOL_SOCKET, socket.SO_PEERCRED, 12))
            if peer_pid != self.a.pid:
                raise RuntimeError(f'endpoint belongs to PID {peer_pid}, not {self.a.pid}')
        identity = Path(f'/proc/{self.a.pid}/stat').read_text().rsplit(')', 1)[1].split()[19]
        if self.cli('inspect', self.a.target)[1]['result']['ir_hash'] != self.inspect()['ir_hash']:
            raise RuntimeError('target and endpoint do not identify the same live code')
        self.xid = self.x11('find')
        self.alive()
        report['window'] = self.xid
        report['pid'] = self.a.pid
        report['target'] = self.a.target
        thread = threading.Thread(target=self.observe, daemon=True)
        thread.start()
        try:
            self.wait_sample(0, lambda f, im: True)
            for index, name in enumerate(NAMES):
                self.alive()
                before_phase = self.state('world.car.path.phase')
                materials = self.state('world.materials') if index >= 2 else None
                car_override = self.state('world.car.material_override') if index >= 2 else None
                live = self.inspect()
                before = self.samples[-1]
                first = before
                if index in (2, 7):
                    before = self.wait_sample(before[0] + 300_000_000, lambda f, im: True)
                text = (EDITS / name).read_text()
                patch = '.patch.' in name
                if patch:
                    prepared = self.tmp / name
                    prepared.write_text(substitute(text, live))
                    command = ['patch', self.a.endpoint, prepared]
                else:
                    command = ['exec', self.a.endpoint, text]
                start = time.monotonic_ns()
                rc, result, timing = self.edit(command)
                end = time.monotonic_ns()
                row = {'edit': name, 'request_ns': start, 'reply_ns': end,
                       'cli_elapsed_ns': end-start, 'response': result, 'exit_code': rc, **timing}
                report['edits'].append(row)
                if index == 8:
                    error = result.get('error', {})
                    if rc != 4 or result.get('ok') or error.get('code') != 'E_PROBATION_TRAP' or not error.get('details', {}).get('rolled_back'):
                        raise RuntimeError(f'expected probation rollback: {result}')
                    recovered = self.inspect()
                    if recovered['ir_hash'] != live['ir_hash'] or recovered['generation'] != live['generation']:
                        raise RuntimeError('rollback did not restore original code and generation')
                    stamp, f, image = self.wait_sample(end, lambda f, im: f['red'] > 3 and f['magenta'] > 3 and f['cyan'] > 3)
                    row['unchanged_green_pixels'] = unchanged_green(before[2], image)
                    if row['unchanged_green_pixels'] < 500:
                        raise RuntimeError('restored scene does not match the pre-trap terrain')
                    row['rollback'] = True
                    row['recovery_observed_after_request_ns'] = stamp - start
                else:
                    if rc or not result.get('ok'):
                        raise RuntimeError(f'edit failed: {result}')
                    base = before[1]
                    if index == 6:
                        if self.state('orbit') is not False:
                            raise RuntimeError('camera did not start in free mode')
                        key_at = time.monotonic_ns()
                        self.x11('key', self.xid, 'o', 'down')
                        self.x11('key', self.xid, 'o', 'up')
                        deadline = time.monotonic() + 10
                        while self.state('orbit') is not True:
                            if time.monotonic() >= deadline:
                                raise RuntimeError('O did not enable orbit camera')
                        predicate = lambda f, im: changed(before[2], im) > 5000
                    elif index in (0, 1, 3, 4, 5):
                        key = {0: 'red', 1: 'magenta', 3: 'cyan', 4: 'rain', 5: 'moon'}[index]
                        predicate = lambda f, im: f[key] > max(3, base[key] + 3)
                    elif index in (2, 7):
                        predicate = lambda f, im: (lambda d: d[0] > 100 and (index != 2 or d[1] > 0))(terrain_change(first[2], before[2], im))
                    else:
                        raise RuntimeError('missing pixel predicate')
                    if predicate(base, before[2]):
                        raise RuntimeError('pixel oracle also accepts the pre-edit view')
                    stamp, f, image = self.wait_sample(key_at if index == 6 else end, predicate)
                    row['observation_after_request_ns'] = stamp - start
                    row['visible_timing_note'] = 'first sampled matching X11 drawable after CLI reply; an upper bound, not the first displayed frame'
                    row['pixel_features_before'] = base
                    row['pixel_features_after'] = f
                    if index in (2, 7):
                        row['stable_green_pixel_changes'], row['stable_green_luminance_delta'] = terrain_change(first[2], before[2], image)
                    if index in (3, 5):
                        key = 'cyan_bounds' if index == 3 else 'moon_bounds'
                        later = self.wait_sample(stamp + 500_000_000, lambda next_f, im: next_f[key] is not None and next_f[key] != f[key], timeout=15)
                        row['motion_bounds'] = [f[key], later[1][key]]
                    if index == 3:
                        cube = self.state('cube')
                        if cube['name']['text'] != 'cube' or cube['mesh'] != 'Box':
                            raise RuntimeError('cube entity did not survive migration')
                        rotation = cube['transform']['rotation']['y']
                        time.sleep(.2)
                        if self.state('cube.transform.rotation.y') == rotation:
                            raise RuntimeError('cube rotation did not advance')
                    if index == 5:
                        row['moon_camera_tracking'] = self.moon_follows_camera()
                    if index == 4:
                        drop = self.wait_sample(stamp, lambda next_f, im: next_f['rain'] > base['rain'] + 3, timeout=15)
                        splash = self.wait_sample(stamp, lambda next_f, im: next_f['splash'] > base['splash'] + 3, timeout=15)
                        rain_before = self.state('rain')
                        time.sleep(.15)
                        rain_after = self.state('rain')
                        if not any(a['splash'] == 0 and b['splash'] == 0 and b['position']['y'] < a['position']['y']
                                   for a, b in zip(rain_before, rain_after)):
                            raise RuntimeError('no raindrop fell between state observations')
                        row['rain_shapes'] = {'drop_ns': drop[0], 'drop_pixels': drop[1]['rain'],
                                              'splash_ns': splash[0], 'splash_pixels': splash[1]['splash']}
                row['frame_gaps'] = self.bracket(start, max(end, stamp))
                if timing:
                    swap_gaps = self.bracket(timing['submit_ns'], timing['submit_reply_ns'])
                    row['update_frame_gaps'] = swap_gaps
                    row['update_gap_excess_ns'] = max(0, swap_gaps['max_ns'] - live['timing']['tick_ms'] * 1_000_000)
                    row['update_gap_note'] = 'observed largest presented-frame gap minus one nominal tick; not an exact host service time'
                else:
                    raise RuntimeError('edit did not reach the host submission')
                self.alive()
                if Path(f'/proc/{self.a.pid}/stat').read_text().rsplit(')', 1)[1].split()[19] != identity:
                    raise RuntimeError('host PID was reused')
                if index >= 2 and (self.state('world.materials') != materials or
                                   self.state('world.car.material_override') != car_override):
                    raise RuntimeError('an edit lost accumulated material state')
                if index >= 3 and self.state('cube.name')['text'] != 'cube':
                    raise RuntimeError('an edit lost the cube entity')
                if index >= 4 and len(self.state('rain')) != 48:
                    raise RuntimeError('an edit lost the rain state')
                car = self.wait_sample(end, lambda next_f, im: next_f['red'] > 3, timeout=15)
                car_next = self.wait_sample(car[0] + 300_000_000,
                    lambda next_f, im: next_f['red'] > 3 and next_f['red_centroid'] != car[1]['red_centroid'], timeout=15)
                row['car_pixel_centroids'] = [car[1]['red_centroid'], car_next[1]['red_centroid']]
                after_phase = self.state('world.car.path.phase')
                if after_phase == before_phase:
                    raise RuntimeError('car path did not progress across edit')
                row['car_phase_before'] = before_phase
                row['car_phase_after'] = after_phase
                if index == 6:
                    self.x11('key', self.xid, 'o', 'down')
                    self.x11('key', self.xid, 'o', 'up')
                    deadline = time.monotonic() + 10
                    while self.state('orbit') is not False:
                        if time.monotonic() >= deadline:
                            raise RuntimeError('O did not restore free camera')
                    free_start = time.monotonic_ns()
                    free_before = self.samples[-1]
                    camera_before = self.state('camera.position')
                    self.x11('key', self.xid, 'w', 'down')
                    time.sleep(.5)
                    self.x11('key', self.xid, 'w', 'up')
                    free = self.wait_sample(free_start, lambda next_f, im: changed(free_before[2], im) > 5000)
                    row['free_camera_observed_ns'] = free[0]
                    row['camera_position_before'] = camera_before
                    row['camera_position_after'] = self.state('camera.position')
                    if row['camera_position_after'] == camera_before:
                        raise RuntimeError('free camera did not move on W')
                    time.sleep(1)
            report['status'] = 'ok'
        finally:
            self.stop_event.set()
            thread.join(timeout=12)
            if thread.is_alive():
                raise RuntimeError('pixel observer did not stop')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for arg in ('zorn', 'target', 'endpoint', 'oracle', 'trace', 'tmp', 'output'):
        parser.add_argument('--' + arg, required=True)
    parser.add_argument('--xvfb-pid', type=int, required=True)
    parser.add_argument('--pid', type=int, required=True)
    args = parser.parse_args()
    report = {'status': 'failed', 'edits': [], 'clock': 'CLOCK_MONOTONIC nanoseconds',
              'pixel_source': 'independent X11 drawable capture', 'frame_source': 'provider window_frame present_ns'}
    try:
        Driver(args).run(report)
    except Exception as e:
        report['error'] = str(e)
    Path(args.output).write_text(json.dumps(report, indent=2) + '\n')
    print(json.dumps(report, indent=2))
    return 0 if report['status'] == 'ok' else 1


if __name__ == '__main__':
    sys.exit(main())
