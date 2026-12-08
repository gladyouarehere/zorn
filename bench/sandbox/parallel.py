#!/usr/bin/env python3
"""Run independent scripted edits against one sandbox, preserving exact-base conflicts."""
import argparse
from concurrent.futures import ThreadPoolExecutor
import json
import math
import os
from pathlib import Path
import re
import socket
import struct
import sys
import threading
import time

if __package__:
    from . import showcase
else:
    import showcase

ROOT = Path(__file__).resolve().parents[2]
HUD = ROOT / 'examples/sandbox/hud/install.patch.zorn'

# State edits own the whole indicated place, not just the individual color channels.
EDITS = [
    (1, 'CAR', 'world.materials.car.base_color', 'vec(1.0, 0.0, 0.0)'),
    (2, 'SHIRT', 'world.materials.person.base_color', 'vec(1.0, 0.0, 1.0)'),
    (3, 'SUN', 'fn:parallel_sun_ambient', ('0.16', '0.55')),
    (4, 'HOUSE', 'world.materials.house.base_color', 'vec(0.0, 1.0, 1.0)'),
    (5, 'LEAVES', 'world.materials.leaves.base_color', 'vec(1.0, 1.0, 0.0)'),
    (6, 'TRUNK', 'world.materials.trunk.base_color', 'vec(0.0, 0.0, 1.0)'),
    (7, 'GROUND', 'world.materials.terrain.base_color', 'vec(0.0, 1.0, 0.0)'),
    (8, 'HILLS', 'fn:terrain_point', ('0.6', '1.2')),
    (9, 'CAR SIZE', 'world.car.transform.scale.y', '1.4'),
    (10, 'HOUSE SIZE', 'world.house.transform.scale.y', '3.8'),
]
EXPECTED = {
    1: (1.0, 0.0, 0.0), 2: (1.0, 0.0, 1.0), 4: (0.0, 1.0, 1.0),
    5: (1.0, 1.0, 0.0), 6: (0.0, 0.0, 1.0), 7: (0.0, 1.0, 0.0),
    9: 1.4, 10: 3.8,
}
CONFLICT = 'world.house.transform.scale.z'
LABELS = {item[0]: item[1] for item in EDITS} | {11: 'CONFLICT A', 12: 'CONFLICT B'}
PROBES = {3: 'parallel_sun_ambient()', 8: 'terrain_point(0.0, 0.0).y'}

# Independent bitmap oracle for the HUD's 5x7 text on the X11 drawable.
FONT = {
    '0': [14, 17, 19, 21, 25, 17, 14], '1': [4, 12, 4, 4, 4, 4, 14],
    '2': [14, 17, 1, 2, 4, 8, 31], '3': [30, 1, 1, 14, 1, 1, 30],
    '4': [2, 6, 10, 18, 31, 2, 2], '5': [31, 16, 16, 30, 1, 1, 30],
    '6': [14, 16, 16, 30, 17, 17, 14], '7': [31, 1, 2, 4, 8, 8, 8],
    '8': [14, 17, 17, 14, 17, 17, 14], '9': [14, 17, 17, 15, 1, 1, 14],
    'A': [14, 17, 17, 31, 17, 17, 17], 'B': [30, 17, 17, 30, 17, 17, 30],
    'C': [14, 17, 16, 16, 16, 17, 14], 'D': [30, 17, 17, 17, 17, 17, 30],
    'E': [31, 16, 16, 30, 16, 16, 31], 'F': [31, 16, 16, 30, 16, 16, 16],
    'G': [14, 17, 16, 23, 17, 17, 15], 'H': [17, 17, 17, 31, 17, 17, 17],
    'I': [14, 4, 4, 4, 4, 4, 14], 'K': [17, 18, 20, 24, 20, 18, 17],
    'L': [16, 16, 16, 16, 16, 16, 31], 'M': [17, 27, 21, 21, 17, 17, 17],
    'N': [17, 25, 21, 19, 17, 17, 17], 'O': [14, 17, 17, 17, 17, 17, 14],
    'R': [30, 17, 17, 30, 20, 18, 17], 'S': [15, 16, 16, 14, 1, 1, 30],
    'T': [31, 4, 4, 4, 4, 4, 4], 'U': [17, 17, 17, 17, 17, 17, 14],
    'V': [17, 17, 17, 17, 17, 10, 4], 'Z': [31, 1, 2, 4, 8, 16, 31],
    ' ': [0] * 7,
}


def hud_pixels(image, row, ident, milliseconds, probe):
    """Count proven glyph pixels, or return zero if the requested row is not displayed."""
    if len(image) != showcase.PIXELS * 3 or not 0 <= row < 12:
        raise ValueError('invalid HUD image or row')
    y = 5 + 10 * row

    def pixel(x, yy):
        offset = (yy * 320 + x) * 3
        return image[offset:offset + 3]

    if any(pixel(5, y + dy) != b'\x00\xff\xff' for dy in range(7)):
        return 0
    if any(pixel(x, y + dy) != bytes(probe) for dy in range(7) for x in range(70, 73)):
        return 0
    chars = [(8 + i * 6, char) for i, char in enumerate(LABELS[ident].ljust(10))]
    chars += [(128 - i * 6, char) for i, char in enumerate(str(milliseconds)[::-1])]
    chars += [(134, 'M'), (140, 'S')]
    count = 7
    for x, char in chars:
        for dy, bits in enumerate(FONT[char]):
            for dx in range(5):
                on = bool(bits & (1 << (4 - dx)))
                if pixel(x + dx, y + dy) != (b'\xff\xff\xff' if on else b'\x00\x00\x00'):
                    return 0
                count += on
    return count


def f32(value):
    return struct.unpack('f', struct.pack('f', value))[0]


def probe_rgb(ident, value):
    if isinstance(value, dict):
        value = tuple(value[axis] for axis in ('x', 'y', 'z'))
    if not isinstance(value, tuple):
        if ident == 8:
            value = f32(f32(value + 1.0) * 0.5)
        elif ident in (9, 10, 11, 12):
            value = f32(value / 4.0)
        value = (value, value, value)
    return [int(f32(max(0.0, min(1.0, f32(channel))) * 255.0)) for channel in value]


def scene_evidence(before, after, ident):
    if len(before) != showcase.PIXELS * 3 or len(after) != len(before):
        raise ValueError('invalid scene image')
    changed = color = 0
    for y in range(180):
        for x in range(320):
            if 4 <= x < 146 and 4 <= y < 124:
                continue
            i = (y * 320 + x) * 3
            r, g, b = after[i:i + 3]
            changed += before[i:i + 3] != after[i:i + 3]
            if ident == 1:
                color += r > 20 and g == 0 and b == 0
            elif ident == 2:
                color += r > 20 and b > 20 and g == 0 and abs(r - b) <= 2
    return changed, color


def overlapping(a, b):
    if a.startswith('fn:') or b.startswith('fn:'):
        return a == b
    return a == b or a.startswith(b + '.') or b.startswith(a + '.')


class Claims:
    """Serialize overlapping places, but allow all disjoint edits to proceed."""
    def __init__(self):
        self.condition = threading.Condition()
        self.active = {}
        self.landed = {}

    def acquire(self, place, ident):
        with self.condition:
            while any(overlapping(place, other) for other in self.active):
                self.condition.wait()
            for other, owner in self.landed.items():
                if overlapping(place, other):
                    return owner
            self.active[place] = ident
            return None

    def release(self, place, ident, landed):
        with self.condition:
            if self.active.pop(place) != ident:
                raise RuntimeError('invalid edit claim')
            if landed:
                self.landed[place] = ident
            self.condition.notify_all()


def declaration(source, name):
    match = re.search(r'(?ms)^fn ' + re.escape(name) + r'\s*\(.*?^}', source)
    if not match:
        raise ValueError(f'function {name} not found in canonical source')
    return match.group()


def derive_patch(source, ir_hash, name, original, old, new):
    current = declaration(source, name)
    if current != original:
        raise Conflict(f'function {name} changed since the edit was authored')
    if current.count(old) != 1:
        raise ValueError(f'expected one {old!r} in {name}')
    return f'patch sandbox base #{ir_hash} {{\n{current.replace(old, new)}\n}}\n'


class Conflict(Exception):
    pass


def scalar(value):
    if isinstance(value, bool) or not isinstance(value, (int, float)) or not math.isfinite(value):
        raise ValueError(f'expected a finite float, got {value!r}')
    text = repr(float(value))
    return text + 'f32'


def transaction(place, initial, value):
    if isinstance(initial, dict):
        checks = [f'assert state.{place}.{field} == {scalar(initial[field])};' for field in ('x', 'y', 'z')]
    else:
        checks = [f'assert state.{place} == {scalar(initial)};']
    return ' '.join(checks + [f'state.{place} = {value};'])


class Parallel:
    def __init__(self, args, report):
        self.args = args
        self.report = report
        self.driver = showcase.Driver(args)
        self.claims = Claims()
        self.report_lock = threading.Lock()
        self.hud_lock = threading.Lock()
        self.hud_count = 0
        self.initial = {}
        self.original = {}
        self.initial_probes = {}
        self.start_ns = 0

    def cli(self, *args):
        return self.driver.cli(*args, allow_failure=True)

    def required(self, *args):
        rc, data = self.cli(*args)
        if rc or not data.get('ok'):
            raise RuntimeError(f'zorn {args[0]} failed ({rc}): {data}')
        return data['result']

    def retry(self, ident, attempt, cause, phase):
        with self.report_lock:
            self.report['retries'].append({'edit': ident, 'attempt': attempt, 'cause': cause,
                                           'phase': phase, 'at_ns': time.monotonic_ns()})

    def exec(self, ident, code, phase):
        for attempt in range(1, 21):
            rc, result = self.cli('exec', self.args.endpoint, code)
            if rc == 0 and result.get('ok'):
                return
            error = result.get('error', {})
            cause = error.get('code')
            if cause == 'E_UNIT_STALE_BASE':
                self.retry(ident, attempt, cause, phase)
                continue
            if (phase == 'edit' and cause == 'E_EXEC_TRAP' and
                    error.get('details', {}).get('fault', {}).get('trap') == 'TRAP_ASSERT'):
                raise Conflict('the property changed since the edit was authored')
            raise RuntimeError(f'exec {ident} failed ({rc}): {result}')
        raise RuntimeError(f'exec {ident} exceeded its stale-base retry limit')

    def eval_probe(self, ident):
        for attempt in range(1, 21):
            rc, result = self.cli('eval', self.args.endpoint, PROBES[ident])
            if rc == 0 and result.get('ok'):
                return result['result']['value']
            cause = result.get('error', {}).get('code')
            if cause == 'E_UNIT_STALE_BASE':
                self.retry(ident, attempt, cause, 'probe')
                continue
            raise RuntimeError(f'eval {ident} failed ({rc}): {result}')
        raise RuntimeError(f'eval {ident} exceeded its stale-base retry limit')

    def patch(self, ident, place, change, barrier):
        name = place.removeprefix('fn:')
        waited = False
        for attempt in range(1, 21):
            source = self.required('source', self.args.endpoint)
            text = derive_patch(source['text'], source['ir_hash'], name, self.original[name], *change)
            path = Path(self.args.tmp) / f'parallel-{ident}.patch.zorn'
            path.write_text(text)
            rc, result = self.cli('verify', self.args.endpoint, path)
            if rc or not result.get('ok'):
                cause = result.get('error', {}).get('code')
                if cause == 'E_PATCH_STALE_BASE':
                    self.retry(ident, attempt, cause, 'verify')
                    continue
                raise RuntimeError(f'verify {ident} failed ({rc}): {result}')
            if barrier is not None and not waited:
                barrier.wait(timeout=120)
                waited = True
            rc, result = self.cli('patch', self.args.endpoint, path)
            if rc == 0 and result.get('ok'):
                return
            cause = result.get('error', {}).get('code')
            if cause == 'E_PATCH_STALE_BASE':
                self.retry(ident, attempt, cause, 'patch')
                continue
            raise RuntimeError(f'patch {ident} failed ({rc}): {result}')
        raise RuntimeError(f'patch {ident} exceeded its stale-base retry limit')

    def capture_row(self, row, ident, milliseconds, after, before, probe):
        path = Path(self.args.tmp) / 'parallel-capture.rgb'
        deadline = time.monotonic() + 20
        while time.monotonic() < deadline:
            stamp = int(self.driver.x11('capture', self.driver.xid, path))
            image = path.read_bytes()
            pixels = hud_pixels(image, row, ident, milliseconds, probe)
            changed, color = scene_evidence(before, image, ident)
            if stamp >= after and pixels and changed and (ident not in (1, 2) or color > 3):
                return stamp, pixels, changed, color
            time.sleep(.04)
        raise RuntimeError(f'HUD row for {LABELS[ident]} was not presented')

    def log(self, ident, landed_ns, before, probe):
        with self.hud_lock:
            row = self.hud_count
            milliseconds = (landed_ns - self.start_ns) // 1_000_000
            # shortcut: the overlay fits ten millisecond digits; refuse longer runs.
            if milliseconds > 9_999_999_999:
                raise RuntimeError('run exceeds the HUD elapsed-time range')
            code = (f'state.hud_ids[{row}usize] = {ident}u32; '
                    f'state.hud_times_ms[{row}usize] = {milliseconds}u64; '
                    f'state.hud_count = {row + 1}u32;')
            self.exec(ident, code, 'hud')
            after = time.monotonic_ns()
            stamp, pixels, changed, color = self.capture_row(row, ident, milliseconds, after, before, probe)
            self.hud_count += 1
            return stamp, pixels, row, changed, color

    def perform(self, edit, agent, barrier=None):
        ident, name, place, change = edit
        owner = self.claims.acquire(place, ident)
        if owner is not None:
            return {'id': ident, 'status': 'conflict', 'owner': owner, 'property': place,
                    'cause': 'overlapping property or definition'}
        released = False
        try:
            path = Path(self.args.tmp) / f'parallel-before-{ident}.rgb'
            self.driver.x11('capture', self.driver.xid, path)
            before = path.read_bytes()
            try:
                if place.startswith('fn:'):
                    self.patch(ident, place, change, barrier)
                else:
                    self.exec(ident, transaction(place, self.initial[place], change), 'edit')
            except Conflict as error:
                return {'id': ident, 'status': 'conflict', 'property': place, 'cause': str(error)}
            landed_ns = time.monotonic_ns()
            self.claims.release(place, ident, True)
            released = True
            current = self.eval_probe(ident) if ident in PROBES else EXPECTED.get(ident, float(change) if ident > 10 else None)
            initial = self.initial_probes[ident] if ident in PROBES else self.initial[place]
            old_probe, probe = probe_rgb(ident, initial), probe_rgb(ident, current)
            if old_probe == probe:
                raise RuntimeError(f'{name} did not change its visible value')
            stamp, pixels, row, changed, color = self.log(ident, landed_ns, before, probe)
            return {'id': ident, 'name': name, 'property': place, 'agent': agent,
                    'kind': 'patch' if place.startswith('fn:') else 'exec', 'status': 'landed',
                    'landed_ns': landed_ns, 'frame_ns': stamp, 'hud_pixels': pixels, 'hud_row': row,
                    'probe_before_rgb': old_probe, 'probe_rgb': probe,
                    'scene_pixels_changed': changed, 'scene_color_pixels': color}
        finally:
            if not released:
                self.claims.release(place, ident, False)

    def run(self):
        Path(self.args.tmp).mkdir(parents=True, exist_ok=True)
        with socket.socket(socket.AF_UNIX) as conn:
            conn.settimeout(5)
            conn.connect(self.args.endpoint)
            peer, _, _ = struct.unpack('3i', conn.getsockopt(socket.SOL_SOCKET, socket.SO_PEERCRED, 12))
            if peer != self.args.pid:
                raise RuntimeError('endpoint belongs to a different host')
        if self.required('inspect', self.args.target)['ir_hash'] != self.driver.inspect()['ir_hash']:
            raise RuntimeError('target and endpoint identify different programs')
        self.driver.xid = self.driver.x11('find')
        self.driver.alive()
        self.report.update(window=self.driver.xid, pid=self.args.pid, target=self.args.target)
        deadline = time.monotonic() + 20
        while not self.driver.frames():
            if time.monotonic() >= deadline:
                raise RuntimeError('sandbox did not present an initial frame')
            time.sleep(.05)
        self.start_ns = time.monotonic_ns()

        live = self.driver.inspect()
        path = Path(self.args.tmp) / 'parallel-hud.patch.zorn'
        path.write_text(showcase.substitute(HUD.read_text(), live))
        self.required('verify', self.args.endpoint, path)
        self.required('patch', self.args.endpoint, path)

        source = self.required('source', self.args.endpoint)
        for _, _, place, _ in EDITS:
            if place.startswith('fn:'):
                name = place.removeprefix('fn:')
                self.original[name] = declaration(source['text'], name)
            else:
                self.initial[place] = self.driver.state(place)
        self.initial[CONFLICT] = self.driver.state(CONFLICT)
        self.initial_probes = {ident: self.eval_probe(ident) for ident in PROBES}

        groups = [[] for _ in range(self.args.agents)]
        for i, edit in enumerate(EDITS):
            groups[i % self.args.agents].append(edit)
        for group in groups:
            group.sort(key=lambda edit: not edit[2].startswith('fn:'))
        patch_workers = sum(any(edit[2].startswith('fn:') for edit in group) for group in groups)
        patch_barrier = threading.Barrier(patch_workers) if patch_workers > 1 else None
        start_barrier = threading.Barrier(self.args.agents)

        def worker(index, group):
            try:
                start_barrier.wait(timeout=120)
                rows = []
                for edit in group:
                    row = self.perform(edit, index + 1, patch_barrier if edit[2].startswith('fn:') else None)
                    if row['status'] != 'landed':
                        raise RuntimeError(f'disjoint edit conflicted: {row}')
                    rows.append(row)
                return rows
            except BaseException:
                if patch_barrier:
                    patch_barrier.abort()
                start_barrier.abort()
                raise

        with ThreadPoolExecutor(max_workers=self.args.agents) as pool:
            futures = [pool.submit(worker, index, group) for index, group in enumerate(groups)]
            for future in futures:
                self.report['edits'].extend(future.result())

        conflict_barrier = threading.Barrier(2)
        def conflict(edit, agent):
            conflict_barrier.wait(timeout=120)
            return self.perform(edit, agent)
        contenders = [(11, 'CONFLICT A', CONFLICT, '1.6'), (12, 'CONFLICT B', CONFLICT, '3.4')]
        with ThreadPoolExecutor(max_workers=2) as pool:
            results = list(pool.map(lambda pair: conflict(*pair), zip(contenders, (1, 2))))
        winners = [r for r in results if r['status'] == 'landed']
        losers = [r for r in results if r['status'] == 'conflict']
        if len(winners) != 1 or len(losers) != 1 or losers[0].get('owner') != winners[0]['id']:
            raise RuntimeError(f'conflict was not resolved safely: {results}')
        self.report['conflicts'].append({'property': CONFLICT, 'landed': winners[0]['id'],
                                         'rejected': losers[0]['id'], 'cause': losers[0]['cause'],
                                         'frame_ns': winners[0]['frame_ns']})

        current_source = self.required('source', self.args.endpoint)['text']
        rows = {row['id']: row for row in self.report['edits']}
        for ident, _, place, change in EDITS:
            if place.startswith('fn:'):
                name = place.removeprefix('fn:')
                if declaration(current_source, name) != self.original[name].replace(*change):
                    raise RuntimeError(f'{name} did not retain the landed edit')
            else:
                actual = self.driver.state(place)
                expected = EXPECTED[ident]
                if isinstance(expected, tuple):
                    actual = tuple(actual[axis] for axis in ('x', 'y', 'z'))
                    matches = all(math.isclose(a, b, abs_tol=1e-6) for a, b in zip(actual, expected))
                else:
                    matches = math.isclose(actual, expected, abs_tol=1e-6)
                if not matches:
                    raise RuntimeError(f'{place} lost its edit: {actual!r}, expected {expected!r}')
                rows[ident]['final_value'] = actual
            rows[ident]['verified'] = True
        expected_conflict = 1.6 if winners[0]['id'] == 11 else 3.4
        if not math.isclose(self.driver.state(CONFLICT), expected_conflict, abs_tol=1e-6):
            raise RuntimeError('the rejected conflict overwrote the winner')

        self.driver.alive()
        end = time.monotonic_ns()
        self.report['frame_gaps'] = self.driver.bracket(self.start_ns, end)
        self.report['edits'].sort(key=lambda row: row['id'])
        self.report['retries'].sort(key=lambda row: row['at_ns'])
        self.report['status'] = 'ok'


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for arg in ('zorn', 'target', 'endpoint', 'oracle', 'trace', 'tmp', 'output'):
        parser.add_argument('--' + arg, required=True)
    parser.add_argument('--xvfb-pid', type=int, required=True)
    parser.add_argument('--pid', type=int, required=True)
    parser.add_argument('--agents', type=int, default=3)
    args = parser.parse_args()
    if args.agents < 1:
        parser.error('--agents must be positive')
    report = {'status': 'failed', 'agents': args.agents, 'edits': [], 'retries': [], 'conflicts': [],
              'clock': 'CLOCK_MONOTONIC nanoseconds',
              'landing_time_note': 'CLI acknowledgement, an upper bound on the actual commit time',
              'pixel_source': 'independent X11 drawable capture',
              'frame_source': 'provider window_frame present_ns'}
    try:
        Parallel(args, report).run()
    except Exception as error:
        report['error'] = str(error)
    Path(args.output).write_text(json.dumps(report, indent=2) + '\n')
    print(json.dumps(report, indent=2))
    return 0 if report['status'] == 'ok' else 1


if __name__ == '__main__':
    sys.exit(main())
