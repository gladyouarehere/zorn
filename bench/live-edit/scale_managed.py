#!/usr/bin/env python3
"""Run the scaling corpus through the real, isolated managed service."""
import argparse
import base64
from contextlib import contextmanager
import hashlib
import re
import json
import os
from pathlib import Path
import platform
import pwd
import secrets
import shutil
import signal
import select
import socket
import subprocess
import sys
import tempfile
import time
sys.path.insert(0, str(Path(__file__).resolve().parent))

import phase_trace

ROOT = Path(__file__).resolve().parents[2]
EXAMPLE = ROOT / 'examples/managed-counter'
CLASSES = ('state', 'code_local', 'code_fanout', 'schema', 'stale_base', 'resource_pressure')

WIRE3_BRIDGE = r'''
import json, os, sys
stream = os.fdopen(int(os.environ["AGENT_FD"]), "r+b", buffering=0)
def exchange(request):
    stream.write(json.dumps(request, separators=(",", ":")).encode() + b"\n")
    reply = stream.readline(16 << 20)
    if not reply.endswith(b"\n"):
        raise RuntimeError("missing or oversized managed reply")
    value = json.loads(reply)
    if value.get("v") != request["v"] or value.get("id") != request["id"]:
        raise RuntimeError("uncorrelated managed reply")
    print(json.dumps(value, separators=(",", ":")), flush=True)
exchange({"v": 2, "id": "negotiate", "method": "negotiate", "params": {"versions": [3]}})
for line in sys.stdin:
    request = json.loads(line)
    exchange(request)
'''


class Wire3Timeout(TimeoutError):
    pass


class Wire3Unavailable(RuntimeError):
    pass


class Wire3:
    """One agent process and one negotiated delegated stream for the whole route."""
    def __init__(self, process, timeout):
        self.process, self.timeout, self.sequence = process, timeout, 0
        self.unavailable = None
        reply = self._read(2, 'negotiate')
        if reply.get('result') != {'version': 3}:
            raise RuntimeError('wire 3 negotiation failed: ' + json.dumps(reply))
        self.negotiation = reply

    def _read(self, version, request_id):
        if not select.select([self.process.stdout], [], [], self.timeout)[0]:
            raise Wire3Timeout('wire 3 reply exceeded deadline')
        line = self.process.stdout.readline()
        if not line:
            raise RuntimeError('wire 3 bridge closed')
        reply = json.loads(line)
        if not isinstance(reply, dict) or reply.get('v') != version or reply.get('id') != request_id:
            raise RuntimeError('uncorrelated wire 3 reply')
        return reply

    def call(self, method, params):
        if self.unavailable is not None:
            raise Wire3Unavailable(self.unavailable)
        self.sequence += 1
        request = {'v': 3, 'id': f'scale-{self.sequence}', 'method': method, 'params': params}
        start = time.monotonic_ns()
        try:
            self.process.stdin.write(json.dumps(request, separators=(',', ':')) + '\n')
            self.process.stdin.flush()
            reply = self._read(3, request['id'])
        except (OSError, ValueError, RuntimeError) as error:
            self.unavailable = f'wire 3 stream unavailable after {method}: {error}'
            self.process.kill()
            if isinstance(error, Wire3Timeout):
                raise Wire3Timeout(f'{method}: {error}') from error
            raise Wire3Unavailable(self.unavailable) from error
        return reply, time.monotonic_ns() - start, 0 if reply.get('ok') else 4

    def close(self):
        self.process.stdin.close()
        try:
            self.process.wait(timeout=self.timeout)
        except subprocess.TimeoutExpired:
            self.process.kill()
            self.process.wait()
        self.process.stdout.close()
        self.process.stderr.close()


@contextmanager
def patch_parameters(call, wire, base, patch):
    if wire == 2:
        yield {'base_commit': base['commit_id'], 'base_ir_hash': base['ir_hash'], 'source': patch}
        return
    data = patch.encode('utf-8')
    artifact = {'length': len(data), 'sha256': hashlib.sha256(data).hexdigest()}
    opened, _ = call('patch_open', {'base_commit': base['commit_id'], 'base_ir_hash': base['ir_hash'],
                                    'patch': artifact})
    transfer_id = opened['transfer_id']
    stream_usable = True
    try:
        for offset in range(0, len(data), 65536):
            part = data[offset:offset + 65536]
            chunk = {'offset': offset, 'length': len(part), 'sha256': hashlib.sha256(part).hexdigest(),
                     'data': base64.b64encode(part).decode('ascii')}
            progress, _ = call('put_chunk', {'transfer_id': transfer_id, 'chunk': chunk})
            if progress.get('next_offset') != offset + len(part):
                raise RuntimeError('patch upload did not advance to the expected offset')
        sealed, _ = call('put_seal', {'transfer_id': transfer_id})
        if sealed.get('artifact') != artifact:
            raise RuntimeError('sealed patch descriptor does not match the uploaded bytes')
        yield {'transfer_id': transfer_id}
    except (Wire3Timeout, Wire3Unavailable):
        stream_usable = False
        raise
    finally:
        if stream_usable:
            call('transfer_close', {'transfer_id': transfer_id})


def empty_report(reason, status='unsupported'):
    return {'mode': 'managed', 'status': status, 'stages': {
        name: {'status': 'not_run', 'duration_ns': None, 'reason': reason} for name in
        ('namespace_validation', 'provision', 'build_sandbox_probe', 'operator_pack', 'bootstrap',
         'navigation_base', 'cold_navigation_query', 'warm_navigation_query',
         'schema_verify_roundtrip', 'schema_submit_roundtrip')}, 'trials': [
        {'class': name, 'status': status, 'duration_ns': None, 'correct': None, 'attempted': False, 'reason': reason}
        for name in CLASSES], 'limits': [reason], 'identity': None,
        'metrics': {'source_bytes': None, 'query_request_bytes': None, 'query_response_bytes': None,
                    'patch_bytes': None, 'peak_rss_bytes': None, 'disk_bytes': None,
                    'missed_frames': None, 'missed_inputs': None}}


def subordinate(path, user, uid):
    try:
        for line in Path(path).read_text().splitlines():
            parts = line.split(':')
            if len(parts) == 3 and parts[0] in (user, str(uid)) and int(parts[2]) > 0:
                return int(parts[1])
    except (OSError, ValueError):
        pass
    return None


def await_ready(proc, log_path, cell, timeout):
    if not select.select([proc.stdout], [], [], timeout)[0]:
        raise TimeoutError(f'daemon bootstrap exceeded {timeout}s')
    line = proc.stdout.readline()
    if not line:
        proc.wait(timeout=5)
        raise RuntimeError(f'zornd did not start (exit {proc.returncode}): {Path(log_path).read_text()[-2000:]}')
    ready = json.loads(line)
    if ready.get('ready') is not True or ready.get('cell') != cell or ready.get('pid') != proc.pid:
        raise RuntimeError(f'unexpected ready line: {ready}')
    return ready


def requests_for(replays):
    return {'state': 'Set current scene stamina to 11, preserving unrelated state.',
            'code_local': f"Change the upper crystal in observed room {replays[0].public()['room']} to +",
            'code_fanout': 'Change all crystal glyphs to +, preserving unrelated tiles.',
            'schema': 'Add a u64 bench_marker field with value 1 to the root state, preserving existing state.',
            'stale_base': 'A previously published navigation base must be refused after a commit.',
            'resource_pressure': 'A transfer reservation over the configured storage quota must not publish a generation.'}


def run_managed(project, scratch, manifest, replays, *, timeout):
    """Use a fresh user/mount namespace; never replace the managed route with local control."""
    project, scratch = Path(project).resolve(), Path(scratch).resolve()
    requests = requests_for(replays)
    encoded = json.dumps(requests, sort_keys=True, separators=(',', ':'), ensure_ascii=False).encode()
    request_hash = hashlib.sha256(encoded).hexdigest()
    wire = 2 if manifest.get('tier') == 'small' else 3
    public_replays = [replay.public() for replay in replays]
    replay_bytes = (json.dumps(public_replays, sort_keys=True, separators=(',', ':')) + '\n').encode()
    job_memory = (8 << 30) if wire == 3 else (1 << 30)
    job_scratch = (1 << 30) if wire == 3 else (64 << 20)
    job_wall_ms = timeout * 1000 if wire == 3 else 10_000
    transfer_budget = max(256 << 20, 2 * job_scratch, 4 * manifest.get('source_bytes', 0))
    store_budget = max(512 << 20, 2 * job_scratch)
    plan = {'requests': requests, 'wire': wire, 'transfer_storage_bytes': transfer_budget,
            'store_tmpfs_bytes': store_budget, 'operator_seed_limit_bytes': 2 * transfer_budget,
            'job_address_space_bytes': job_memory, 'job_scratch_bytes': job_scratch, 'job_wall_ms': job_wall_ms,
            'transfer_in_flight_limit': 8, 'reservation_bytes': transfer_budget + 1,
            'profile_deadline_seconds': max(120, 32 * timeout + 120),
            'room': public_replays[0]['room'], 'replays': public_replays,
            'replay_sha256': hashlib.sha256(replay_bytes).hexdigest(), 'timeout_seconds': timeout,
            'phase_trace': 'operator-only stderr, CLOCK_MONOTONIC'}
    plan_hash = hashlib.sha256(json.dumps(plan, sort_keys=True, separators=(',', ':'),
                                          ensure_ascii=False).encode()).hexdigest()
    def failure(reason, status='unsupported'):
        return dict(empty_report(reason, status), requests=requests, requests_sha256=request_hash,
                    wire=wire, plan=plan, plan_sha256=plan_hash)
    uid, gid = os.getuid(), os.getgid()
    user = pwd.getpwuid(uid).pw_name
    auid, agid = subordinate('/etc/subuid', user, uid), subordinate('/etc/subgid', user, uid)
    bindir = Path(os.environ.get('ZORN_BIN_DIR', ROOT / 'compiler/target/debug')).resolve()
    host = Path(os.environ.get('ZORN_HOST', ROOT / 'runtime/build/zorn-host')).resolve()
    home = Path(os.environ.get('HOME', ''))
    required = ['/usr/bin/python3', '/usr/bin/unshare', '/usr/bin/setpriv', '/usr/bin/mount',
                '/usr/bin/umount', '/usr/bin/bwrap', '/usr/bin/cc']
    required += [str(bindir / name) for name in ('zorn', 'zornd', 'zorn-build-job', 'zorn-build-worker')]
    required += [str(host)]
    missing = [p for p in required if not os.access(p, os.X_OK)]
    missing += [name for name in ('newuidmap', 'newgidmap') if not shutil.which(name)]
    if platform.system() != 'Linux' or platform.machine() != 'x86_64':
        return failure('managed release requires x86-64 Linux')
    if uid == 0 or auid in (None, 0, uid) or agid in (None, 0, gid):
        return failure('managed route requires an unprivileged operator and distinct subordinate UID/GID mappings')
    if missing:
        return failure('missing managed prerequisites: ' + ', '.join(missing))
    if not home.is_dir() or home.stat().st_mode & 0o077:
        return failure('operator HOME must exist and deny group/other access')
    if not scratch.is_dir() or any(scratch.iterdir()):
        return failure('scratch must be an empty writable directory', 'failed')
    # UNIX socket paths must fit even when the caller's scratch path is long.
    with tempfile.TemporaryDirectory(prefix='zorn-scale-', dir='/var/tmp') as tmp:
        os.chmod(tmp, 0o711)
        work = Path(tmp) / 'w'
        work.mkdir()
        config = {'project': str(project), 'manifest': manifest, 'work': str(work), 'bin_dir': str(bindir),
                  'host': str(host), 'operator': f'{uid}:{gid}', 'agent': f'{auid}:{agid}',
                  'operator_home': str(home), 'timeout': timeout, 'requests': requests, 'requests_sha256': request_hash,
                  'wire': wire, 'room': plan['room'], 'plan': plan, 'plan_sha256': plan_hash}
        config_path = Path(tmp) / 'config.json'
        config_path.write_text(json.dumps(config))
        os.chmod(config_path, 0o600)
        maps = [f'--map-users={uid}:{uid}:1', f'--map-users={auid}:{auid}:1',
                f'--map-groups={gid}:{gid}:1', f'--map-groups={agid}:{agid}:1']
        cmd = ['/usr/bin/unshare', '--user', '--mount', '--keep-caps', *maps, '--',
               '/usr/bin/python3', '-I', str(Path(__file__).resolve()), '--child', str(config_path)]
        p = subprocess.Popen(cmd, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, start_new_session=True)
        try:
            stdout, stderr = p.communicate(timeout=plan['profile_deadline_seconds'])
        except subprocess.TimeoutExpired:
            try:
                os.killpg(p.pid, signal.SIGTERM)
            except ProcessLookupError:
                pass
            try:
                stdout, stderr = p.communicate(timeout=10)
            except subprocess.TimeoutExpired:
                os.killpg(p.pid, signal.SIGKILL)
                stdout, stderr = p.communicate()
            try:
                os.killpg(p.pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
            result = failure('managed profile deadline exceeded; process group terminated', 'limited')
            result['partial_stdout'] = stdout[-4000:]
            result['partial_stderr'] = stderr[-4000:]
            return result
        marker = 'SCALE_MANAGED_RESULT '
        lines = [line[len(marker):] for line in stdout.splitlines() if line.startswith(marker)]
        if len(lines) != 1:
            return failure('managed namespace failed: ' + (stderr.strip() or stdout.strip() or f'exit {p.returncode}')[-2000:])
        try:
            return json.loads(lines[0])
        except ValueError as error:
            return failure('invalid managed child report: ' + str(error), 'failed')


def child(config):
    sys.path[:0] = [str(EXAMPLE)]
    from launcher import Demo, descendants

    timeout = config['timeout']
    report = empty_report('not attempted')
    report['requests'] = config['requests']
    report['plan'] = config['plan']
    report['plan_sha256'] = config['plan_sha256']
    report['wire'] = config['wire']
    report['requests_sha256'] = config['requests_sha256']
    report['limits'] = [
        'The delegated API has no call, tick or exec; recorded replay inputs cannot be injected into the managed game.',
        'The first navigation query is a cold client query, not an isolated index-build measurement.',
        'Query bytes count CLI stdin and stdout JSON, not the delegated wire framing.',
        'Frame pacing and missed input are not observed by this headless managed route.',
        'Only bounded navigation responses enter the editor; full canonical source is not downloaded.',
    ]
    report['trials'] = {row['class']: row for row in report['trials']}
    report['trials']['state']['reason'] = 'Managed delegation has no state mutation, call, tick or exec method.'
    args = argparse.Namespace(example=str(EXAMPLE), work=config['work'], bin_dir=config['bin_dir'],
                              host=config['host'], operator=config['operator'], agent=config['agent'],
                              operator_home=config['operator_home'], quota=str(config['plan']['store_tmpfs_bytes']))
    class QuotaDemo(Demo):
        def operator_env(self):
            env = {**super().operator_env(), 'ZORN_MANAGED_TRANSFER_STORAGE': str(config['plan']['transfer_storage_bytes']),
                   'ZORN_MANAGED_WIRE': str(config['wire']), 'ZORN_PHASE_TRACE': '1'}
            if config['wire'] == 3:
                env.update(ZORN_MANAGED_JOB_MEMORY=str(config['plan']['job_address_space_bytes']),
                           ZORN_MANAGED_JOB_SCRATCH=str(config['plan']['job_scratch_bytes']),
                           ZORN_MANAGED_JOB_WALL_MS=str(config['plan']['job_wall_ms']))
            return env
    demo = QuotaDemo(args)
    query_in = query_out = 0
    wire3 = None

    def stage(name, function):
        start = time.monotonic_ns()
        try:
            result = function()
        except Exception as error:
            report['stages'][name] = {'status': 'failed', 'duration_ns': time.monotonic_ns() - start,
                                      'error': str(error)}
            raise
        report['stages'][name] = {'status': 'ok', 'duration_ns': time.monotonic_ns() - start}
        return result

    def run(role, argv, data=None, fd=None):
        proc = demo.spawn(role, argv, pass_fd=fd, env=demo.agent_env() if role == 'agent' else demo.operator_env(),
                          cwd=demo.home if role == 'agent' else demo.op_dir,
                          stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
        try:
            out, err = proc.communicate(data, timeout=timeout)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.communicate()
            raise TimeoutError(f'{argv[-1]} exceeded {timeout}s')
        return proc.returncode, out, err

    def rpc(method, params=None):
        nonlocal query_in, query_out
        payload = json.dumps(params or {}, separators=(',', ':'))
        if wire3 is not None:
            reply, elapsed, rc = wire3.call(method, params or {})
            out = json.dumps(reply, separators=(',', ':'))
        else:
            argv = [str(Path(demo.kit) / 'zorn'), '--json', 'managed', '--fd',
                    str(demo.daemon['agent_end'].fileno()), method]
            start = time.monotonic_ns()
            rc, out, err = run('agent', argv, payload, demo.daemon['agent_end'].fileno())
            elapsed = time.monotonic_ns() - start
        if method in ('navigate', 'navigation_base'):
            query_in += len(payload.encode())
            query_out += len(out.encode())
        try:
            reply = json.loads(out)
        except ValueError as error:
            raise RuntimeError(f'{method}: invalid reply ({rc}): {out[-1000:]}') from error
        return reply, elapsed, rc

    def measured(method, params, phases, base_hash, candidate):
        log_path = demo.daemon['log']
        offset = Path(log_path).stat().st_size
        start = time.monotonic_ns()
        reply = None
        try:
            reply, elapsed, rc = rpc(method, params)
            return reply, elapsed, rc
        finally:
            end = time.monotonic_ns()
            try:
                events = phase_trace.read_from(log_path, offset)
            except OSError:
                events = []
            result = reply.get('result', {}) if isinstance(reply, dict) else {}
            if not isinstance(result, dict):
                result = {}
            phases[method] = phase_trace.summarize(
                events, start, end, base=base_hash, candidate=candidate or result.get('ir_hash'),
                committed=result.get('status') == 'committed')

    def successful(method, params=None, *, phases=None, base_hash=None, candidate=None):
        reply, elapsed, rc = (measured(method, params, phases, base_hash, candidate)
                              if phases is not None else rpc(method, params))
        if rc or not reply.get('ok'):
            raise RuntimeError(f'{method}: {json.dumps(reply)[:2000]}')
        return reply['result'], elapsed

    def navigate(base, query, **page):
        return successful('navigate', {'schema': 'zorn.navigation/v1', 'base': base, 'query': query, **page})

    def snippet(base, definition):
        chunks, offset = [], 0
        while offset is not None:
            result, _ = navigate(base, {'kind': 'snippet', 'def': definition}, offset=offset, limit=64)
            if result.get('base') != base or len(result.get('text', '').encode()) > 64:
                raise RuntimeError('invalid bounded navigation page')
            chunks.append(result['text'])
            next_offset = result['next_offset']
            if next_offset is not None and next_offset <= offset:
                raise RuntimeError('navigation did not advance')
            offset = next_offset
            if sum(len(x.encode()) for x in chunks) > 65536:
                raise RuntimeError('declaration exceeds 64 KiB discovery budget')
        return ''.join(chunks)

    def pack():
        target = Path(config['project'])
        seed = Path(demo.op_dir) / 'game.zorn'
        cmd = ['/bin/sh', '-c', 'umask 077; ulimit -f "$3"; exec "$ZORN" pack "$1" > "$2"', 'sh',
               str(target / config['manifest']['project']), str(seed),
               str(config['plan']['operator_seed_limit_bytes'] // 512)]
        rc, out, err = run('operator', cmd)
        if rc:
            raise RuntimeError(f'operator pack failed ({rc}): {err[-2000:]} {out[-1000:]}')
        size = seed.stat().st_size
        if not 0 < size <= config['plan']['operator_seed_limit_bytes']:
            raise RuntimeError('operator packed seed is empty or exceeds its configured file limit')
        digest = hashlib.sha256()
        with seed.open('rb') as source:
            for block in iter(lambda: source.read(1024 * 1024), b''):
                digest.update(block)
            os.fsync(source.fileno())
        directory = os.open(demo.op_dir, os.O_RDONLY | os.O_DIRECTORY)
        try:
            os.fsync(directory)
        finally:
            os.close(directory)
        report['operator_seed'] = {'bytes': size, 'sha256': digest.hexdigest(), 'fsynced': True,
                                   'limit_bytes': config['plan']['operator_seed_limit_bytes']}
        demo.cell, demo.seed = 'game', str(seed)
        return seed

    def host_identity():
        hosts = [pid for pid, (comm, _) in descendants(demo.daemon['pid']).items() if comm == 'zorn-host']
        if len(hosts) != 1 or not Path(f'/proc/{hosts[0]}/exe').samefile(Path(demo.bin) / 'zorn-host'):
            raise RuntimeError('cannot identify exactly one production managed host')
        pid = hosts[0]
        return {'pid': pid, 'starttime': Path(f'/proc/{pid}/stat').read_text().rsplit(')', 1)[1].split()[19]}

    def boot():
        demo.generation += 1
        ours, theirs = socket.socketpair(socket.AF_UNIX, socket.SOCK_STREAM)
        log_path = os.path.join(demo.logs, f'zornd-{demo.generation}.log')
        argv = [os.path.join(demo.bin, 'zornd'), '--cell', demo.cell, '--store', demo.store,
                '--runtime-dir', demo.runtime, '--agent-fd', str(theirs.fileno()), '--initial', demo.seed]
        try:
            with open(log_path, 'ab') as err:
                proc = demo.spawn('operator', argv, pass_fd=theirs.fileno(), env=demo.operator_env(),
                                  stdout=subprocess.PIPE, stderr=err)
            demo.daemon = {'proc': proc, 'agent_end': ours, 'log': log_path, 'pid': proc.pid}
            return await_ready(proc, log_path, demo.cell, timeout)
        finally:
            theirs.close()
            if demo.daemon is None:
                ours.close()

    try:
        stage('namespace_validation', demo.check_namespace)
        stage('provision', demo.provision)
        stage('build_sandbox_probe', demo.probe_sandbox)
        seed = stage('operator_pack', pack)
        report['metrics']['operator_packed_source_bytes'] = seed.stat().st_size
        stage('bootstrap', boot)
        identity = host_identity()
        probe = ('import json,os,sys; print(json.dumps([os.getuid(),'
                 '*[os.access(p,os.R_OK) for p in sys.argv[1:]],os.access(sys.argv[-2],os.X_OK)]))')
        rc, out, err = run('agent', ['/usr/bin/python3', '-I', '-c', probe, demo.op_dir, demo.seed, demo.runtime,
                                     config['project'], str(Path(config['project']) / config['manifest']['project'])])
        seen = json.loads(out) if rc == 0 else None
        if seen != [demo.agent[0], False, False, False, False, False, False]:
            raise RuntimeError(f'agent isolation probe failed: {seen} {err}')
        report['identity'] = {'operator_uid': demo.operator[0], 'agent_uid': demo.agent[0],
                              'agent_private_access_probe': seen, 'host': identity}
        if config['wire'] == 3:
            proc = demo.spawn('agent', ['/usr/bin/python3', '-I', '-u', '-c', WIRE3_BRIDGE],
                              pass_fd=demo.daemon['agent_end'].fileno(), env=demo.agent_env(), cwd=demo.home,
                              stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, bufsize=1)
            try:
                wire3 = stage('wire3_negotiate', lambda: Wire3(proc, timeout))
            except Exception:
                proc.kill()
                proc.communicate()
                raise
            report['stages']['wire3_negotiate']['reply'] = wire3.negotiation
        base = None
        query = {'kind': 'symbols', 'name': 'game.step'}
        try:
            response, t, rc = rpc('navigation_base')
            report['stages']['navigation_base'] = {'status': 'ok' if rc == 0 else 'refused',
                                                    'duration_ns': t, 'reply': response}
            if rc or not response.get('ok'):
                raise RuntimeError(json.dumps(response))
            base = response['result']['base']
            cold, cold_ns = navigate(base, query)
            warm, warm_ns = navigate(base, query)
            report['stages']['cold_navigation_query'] = {'status': cold.get('status'), 'duration_ns': cold_ns, 'result': cold}
            report['stages']['warm_navigation_query'] = {'status': warm.get('status'), 'duration_ns': warm_ns, 'result': warm}
        except Exception as error:
            base = None
            report['limits'].append('delegated navigation unavailable: ' + str(error))
            for name in ('code_local', 'code_fanout', 'schema', 'stale_base'):
                report['trials'][name].update(status='unsupported', attempted=True,
                                               reason='delegated navigation unavailable: ' + str(error))
        report['metrics']['source_bytes'] = 0

        def game_scene():
            result, _ = successful('state', {'path': 'scene', 'limit': 192})
            scene = result['value']
            if result.get('truncated') or len(scene['frame']) != 192:
                raise RuntimeError('framebuffer state is incomplete')
            return scene

        def discover(room):
            step = snippet(base, {'kind': 'function', 'name': 'game.step'})
            roots = re.findall(r'([A-Za-z_][\w]*::visit)\(inout s\.scene,', step)
            if len(roots) != 1:
                raise RuntimeError('cannot identify the live scene routing entry')
            name = roots[0]
            for _ in range(8):
                text = snippet(base, {'kind': 'function', 'name': name})
                choices = re.findall(r'if s\.room < (\d+)usize \{\s*([\w:]+)\(inout s, action\);', text)
                if not choices:
                    return name, text
                chosen = next((callee for bound, callee in choices if room < int(bound)), None)
                if chosen is None:
                    raise RuntimeError('current room has no navigation route')
                name = chosen if '::' in chosen else name.rsplit('::', 1)[0] + '::' + chosen
            raise RuntimeError('scene routing exceeded the discovery budget')

        for kind in ('code_local', 'code_fanout'):
            if base is None:
                continue
            timings = {'verify': None, 'submit': None}
            start = time.monotonic_ns()
            try:
                original = game_scene()
                if kind == 'code_local' and original['room'] != config['room']:
                    report['trials'][kind] = {'class': kind, 'status': 'unsupported', 'attempted': True,
                        'duration_ns': None, 'correct': None, 'observed_room': original['room'],
                        'requested_room': config['room'],
                        'reason': 'managed delegation cannot queue the requested replay room'}
                    continue
                owner, visit = discover(original['room'])
                match = re.search(r'if !s\.upper \{\s*([\w:]+)\(inout s, in upper_at\);', visit)
                if not match:
                    raise RuntimeError('upper crystal renderer is not uniquely discoverable')
                renderer = match.group(1)
                if '::' not in renderer:
                    renderer = owner.rsplit('::', 1)[0] + '::' + renderer
                declaration = snippet(base, {'kind': 'function', 'name': renderer})
                if kind == 'code_local':
                    old, new = 'materials::crystal()', 'materials::Material { glyph: 43 }'
                    stars = [i for i in range(32, 48) if original['frame'][i] == 42]
                    if len(stars) != 1:
                        raise RuntimeError('the observed upper crystal is not unique')
                    expected = list(original['frame'])
                    expected[stars[0]] = 43
                else:
                    lower = re.search(r'if !s\.lower \{\s*([\w:]+)\(inout s, in lower_at\);', visit)
                    if not lower:
                        raise RuntimeError('lower crystal renderer is not uniquely discoverable')
                    lower_name = lower.group(1)
                    if '::' not in lower_name:
                        lower_name = owner.rsplit('::', 1)[0] + '::' + lower_name
                    lower_text = snippet(base, {'kind': 'function', 'name': lower_name})
                    calls = re.findall(r'let paint = ([\w:]+)\(\);', lower_text)
                    if len(calls) != 1 or '::' not in calls[0]:
                        raise RuntimeError('shared crystal material is not uniquely discoverable')
                    renderer = calls[0]
                    declaration = snippet(base, {'kind': 'function', 'name': renderer})
                    old, new = 'glyph: 42', 'glyph: 43'
                    expected = [43 if glyph == 42 else glyph for glyph in original['frame']]
                    if expected == original['frame']:
                        raise RuntimeError('no unmodified crystal is visible in the observed frame')
                if declaration.count(old) != 1:
                    raise RuntimeError('discovered declaration lacks the unique requested edit')
                editor = ('import json,sys; p=json.load(sys.stdin); '
                          'print("patch game base #"+p["ir"]+" {\\n"+'
                          'p["text"].replace(p["old"],p["new"],1)+"\\n}")')
                rc, patch, err = run('agent', ['/usr/bin/python3', '-I', '-c', editor],
                                     json.dumps({'ir': base['ir_hash'], 'text': declaration, 'old': old, 'new': new}))
                if rc:
                    raise RuntimeError('agent patch construction failed: ' + err)
                upload_started = time.monotonic_ns()
                with patch_parameters(successful, config['wire'], base, patch) as params:
                    upload_ns = time.monotonic_ns() - upload_started if config['wire'] == 3 else None
                    verified, verify_ns = successful('verify', params, phases=timings, base_hash=base['ir_hash'])
                    receipt, submit_ns = successful('submit', {**params, 'nonce': secrets.token_hex(16)},
                                                    phases=timings, base_hash=base['ir_hash'],
                                                    candidate=verified['ir_hash'])
                phase_trace.require(timings['verify'], 'verification', commit=False)
                phase_trace.require(timings['submit'], 'verification', 'c_generation', 'c_compilation',
                                    'snapshot_clone', 'publication')
                deadline = time.monotonic() + timeout
                while True:
                    observed = game_scene()
                    if observed['frame'] == expected or time.monotonic() >= deadline:
                        break
                    time.sleep(.02)
                effect_ns = time.monotonic_ns() - start
                next_base, _ = successful('navigation_base')
                next_base = next_base['base']
                correct = (observed['frame'] == expected and all(original[k] == observed[k] for k in original if k != 'frame')
                           and receipt.get('status') == 'committed' and next_base['ir_hash'] == verified['ir_hash']
                           and host_identity() == identity)
                report['trials'][kind] = {'class': kind, 'status': 'ok' if correct else 'failed', 'attempted': True,
                    'correct': correct, 'duration_ns': effect_ns if correct else None, 'before': original,
                    'observed': observed, 'expected_frame': expected, 'declaration': renderer,
                    'patch_upload_ns': upload_ns, 'verify_roundtrip_ns': verify_ns, 'submit_roundtrip_ns': submit_ns,
                    'patch_bytes': len(patch.encode()), 'patch': patch, 'receipt': receipt, 'same_host': host_identity() == identity,
                    'phases': timings}
                base = next_base
            except Exception as error:
                report['trials'][kind] = {'class': kind, 'status': 'failed', 'attempted': True,
                                          'duration_ns': None, 'correct': None, 'reason': str(error), 'phases': timings}
                try:
                    refreshed, _ = successful('navigation_base')
                    base = refreshed['base']
                except Exception:
                    base = None

        # Discover both declarations through the published index, never through corpus internals.
        schema_start = time.monotonic_ns()
        timings = {'verify': None, 'submit': None}
        stale_attempted = False
        try:
            if base is None:
                raise RuntimeError(wire3.unavailable if wire3 is not None and wire3.unavailable
                                   else 'delegated navigation unavailable')
            before, _ = successful('inspect')
            root, _ = successful('state')
            type_name, cell = root['type'], before['cell']
            struct = snippet(base, {'kind': 'type', 'name': type_name})
            init = snippet(base, {'kind': 'function', 'name': cell + '.init'})
            editor = '''import json,sys
p=json.load(sys.stdin)
t,c,s,i=p["type"],p["cell"],p["struct"],p["init"]
if not s.startswith("struct "+t+" {") or "bench_marker" in s:
    raise ValueError("root state declaration is not an editable struct")
literal="return "+t+" {"
if i.count(literal)!=1 or not s.rstrip().endswith("}"):
    raise ValueError("initializer is not a uniquely editable root literal")
s=s.rstrip()[:-1]+"    bench_marker: u64,\\n}"
i=i.replace(literal,literal+"\\n        bench_marker: 1u64,",1)
print("patch "+c+" base #"+p["ir"]+" {\\n"+s+"\\n"+i+"\\nmigrate "+t+"#"+p["layout"]+" -> "+t+" (old) { return "+t+" { bench_marker: 1u64, ..old }; }\\n}")
'''
            rc, patch, err = run('agent', ['/usr/bin/python3', '-I', '-c', editor],
                                 json.dumps({'type': type_name, 'cell': cell, 'struct': struct, 'init': init,
                                             'ir': base['ir_hash'], 'layout': before['state_type_hash']}))
            if rc:
                raise RuntimeError('agent could not construct migration: ' + err[-1500:])
            report['metrics']['patch_bytes'] = len(patch.encode())
            upload_started = time.monotonic_ns()
            with patch_parameters(successful, config['wire'], base, patch) as params:
                upload_ns = time.monotonic_ns() - upload_started if config['wire'] == 3 else None
                verified, verify_ns = successful('verify', params, phases=timings, base_hash=base['ir_hash'])
                report['stages']['schema_verify_roundtrip'] = {'status': 'ok', 'duration_ns': verify_ns,
                                                                 'result': verified}
                preserved_before, _ = successful('state', {'limit': 256})
                receipt, submit_ns = successful('submit', {**params, 'nonce': secrets.token_hex(16)},
                                                phases=timings, base_hash=base['ir_hash'], candidate=verified['ir_hash'])
            phase_trace.require(timings['verify'], 'verification', commit=False)
            phase_trace.require(timings['submit'], 'verification', 'c_generation', 'c_compilation',
                                'migration', 'publication')
            if timings['submit']['snapshot_clone'] is not None:
                raise ValueError('migration unexpectedly attributed a snapshot clone')
            report['stages']['schema_submit_roundtrip'] = {'status': 'ok', 'duration_ns': submit_ns,
                                                             'result': receipt}
            after, _ = successful('inspect')
            state, _ = successful('state', {'limit': 256})
            effect_ns = time.monotonic_ns() - schema_start
            value = state.get('value')
            old_value = preserved_before.get('value')
            preserved = (isinstance(value, dict) and isinstance(old_value, dict)
                         and not state.get('truncated') and not preserved_before.get('truncated')
                         and {k: v for k, v in value.items() if k != 'bench_marker'} == old_value)
            next_base, _ = successful('navigation_base')
            next_base = next_base['base']
            same = host_identity() == identity
            correct = (receipt.get('status') == 'committed' and after.get('commit_id') == receipt.get('commit_id')
                       and after.get('ir_hash') == verified.get('ir_hash') and isinstance(value, dict)
                       and value.get('bench_marker') == 1 and preserved
                       and same and next_base['ir_hash'] == after['ir_hash'])
            report['trials']['schema'] = {'class': 'schema', 'status': 'ok' if correct else 'failed',
                'duration_ns': effect_ns if correct else None, 'correct': correct, 'attempted': True, 'state': state,
                'preserved_state_before': preserved_before, 'preserved_state_equal': preserved, 'patch': patch,
                'patch_upload_ns': upload_ns, 'patch_bytes': len(patch.encode()),
                'before': base, 'after': next_base, 'same_host': same, 'phases': timings,
                'timing_scope': 'request delivery through independent live state observation'}
            stale_attempted = True
            stale, stale_ns, _ = rpc('navigate', {'schema': 'zorn.navigation/v1', 'base': base, 'query': query})
            fresh, fresh_ns = navigate(next_base, query)
            stale_ok = stale.get('error', {}).get('code') == 'E_NAVIGATION_STALE_BASE' and fresh.get('base') == next_base
            report['trials']['stale_base'] = {'class': 'stale_base', 'status': 'refused' if stale_ok else 'failed',
                'duration_ns': stale_ns, 'correct': stale_ok, 'attempted': True, 'reply': stale,
                'fresh_query_duration_ns': fresh_ns, 'fresh_query': fresh}
        except Exception as error:
            if base is not None and report['trials']['schema'].get('status') != 'ok':
                report['trials']['schema'] = {'class': 'schema', 'status': 'failed', 'duration_ns': None,
                                               'correct': None, 'attempted': True, 'reason': str(error), 'phases': timings}
            report['trials']['stale_base'].update(status='unobserved', duration_ns=None, correct=None,
                attempted=stale_attempted, reason='Stale-base control could not complete: ' + str(error))

        pressure_attempted = False
        try:
            if config['wire'] != 3:
                report['trials']['resource_pressure'].update(status='unsupported', attempted=False,
                    reason='wire 2 has no transfer reservation API; this run keeps the same host and does not switch backends')
            else:
                if wire3 is not None and wire3.unavailable:
                    raise Wire3Unavailable(wire3.unavailable)
                journal = Path(demo.store, 'cell/journal.ndjson')
                before_journal = hashlib.sha256(journal.read_bytes()).hexdigest()
                before, _ = successful('inspect')
                state_before, _ = successful('state', {'path': 'scene', 'limit': 192})
                artifact = {'length': config['plan']['reservation_bytes'], 'sha256': '0' * 64}
                params = {'base_commit': before['commit_id'], 'base_ir_hash': before['ir_hash'], 'patch': artifact}
                pressure_attempted = True
                reply, elapsed, _ = rpc('patch_open', params)
                after, _ = successful('inspect')
                state_after, _ = successful('state', {'path': 'scene', 'limit': 192})
                after_journal = hashlib.sha256(journal.read_bytes()).hexdigest()
                error = reply.get('error', {})
                keys = ('commit_id', 'ir_hash', 'granted', 'state_type_hash')
                unchanged = (all(before.get(k) == after.get(k) for k in keys)
                             and state_before == state_after and before_journal == after_journal
                             and host_identity() == identity)
                refused = (error.get('code') == 'E_TRANSFER_LIMIT'
                           and error.get('details', {}).get('resource') == 'storage'
                           and error.get('details', {}).get('limit') == config['plan']['transfer_storage_bytes']
                           and unchanged)
                report['trials']['resource_pressure'] = {'class': 'resource_pressure',
                    'status': 'refused' if refused else 'failed', 'duration_ns': elapsed,
                    'correct': refused, 'attempted': True, 'reply': reply, 'params': params,
                    'descriptor_note': 'syntactic digest only; reservation refused before upload',
                    'before': before, 'after': after, 'state_before': state_before, 'state_after': state_after,
                    'unchanged': unchanged, 'journal_sha256_before': before_journal,
                    'journal_sha256_after': after_journal}
        except Exception as error:
            report['trials']['resource_pressure'] = {'class': 'resource_pressure', 'status': 'unobserved',
                'duration_ns': None, 'correct': None, 'attempted': pressure_attempted, 'reason': str(error)}
        report['metrics']['query_request_bytes'] = query_in
        report['metrics']['query_response_bytes'] = query_out
        report['metrics']['disk_bytes'] = sum(p.stat().st_size for p in Path(demo.store).rglob('*') if p.is_file())
        rows = report['trials'].values()
        complete = all((r['status'] in ('ok', 'refused') and r.get('correct') is True) or
                       (r['status'] == 'unsupported' and r.get('reason') not in (None, 'not attempted')) for r in rows)
        report['status'] = 'ok' if complete else 'limited'
    except Exception as error:
        report['status'] = 'limited'
        report['limits'].append('managed setup failed: ' + str(error))
        for row in report['trials'].values():
            if row.get('reason') == 'not attempted':
                row['reason'] = 'managed setup failed: ' + str(error)
    finally:
        if wire3 is not None:
            wire3.close()
        demo.cleanup()
        shutil.rmtree(demo.work)
    report['trials'] = list(report['trials'].values())
    return report


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--child', required=True)
    args = parser.parse_args()
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(130))
    try:
        result = child(json.loads(Path(args.child).read_text()))
    except Exception as error:
        result = empty_report('managed child failed: ' + str(error), 'failed')
    print('SCALE_MANAGED_RESULT ' + json.dumps(result, separators=(',', ':')), flush=True)


if __name__ == '__main__':
    main()
