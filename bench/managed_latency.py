"""Compare standalone and two-UID managed hosts via the managed-counter launcher."""
import contextlib
import hashlib
import json
import math
import os
from pathlib import Path
import platform
import select
import shutil
import signal
import subprocess
import sys
import time
from time import monotonic_ns

ROOT = Path(__file__).resolve().parents[1]
sys.dont_write_bytecode = True
sys.path.insert(0, str(ROOT / 'tests/e2e/managed'))
from qualify import Client, Demo, DemoError, main
from launcher import descendants, gone

# Same occupied arena payload as the standalone 1 MiB benchmark, no clock grant.
SEED = '''struct P { a: u64, b: u64, c: u64, d: u64 }
struct S { marker: u64, ps: Arena<P> }
cell counter { state: S; caps: []; invariant: arena_len(in state.ps) == 32768; }
fn counter.init() -> S {
    let mut ps: Arena<P> = arena_new();
    for i in 0u64..32768u64 { arena_alloc(inout ps, P { a: i, b: i, c: i, d: i }); }
    return S { marker: 0, ps: move ps };
}
fn counter.step(inout s: S, dt: f64) -> void { s.marker = 0; }
'''
PATCH = 'patch counter base #@BASE@ { fn counter.step(inout s: S, dt: f64) -> void { s.marker = 73; } }'
MIGRATE = '''patch counter base #@BASE@ {
    struct S { marker: u64, ps: Arena<P>, revision: u64 }
    migrate S#@STATE@ -> S (old) { return S { revision: 17, ..old }; }
    fn counter.init() -> S {
        let mut ps: Arena<P> = arena_new();
        for i in 0u64..32768u64 { arena_alloc(inout ps, P { a: i, b: i, c: i, d: i }); }
        return S { marker: 0, ps: move ps, revision: 17 };
    }
}'''

# The timer runs in the actual agent/operator UID, around only send + complete reply. A
# persistent process and connection keep interpreter/CLI startup out of RPC measurements.
BRIDGE = r'''
import json, socket, sys, time
if sys.argv[1] == 'fd':
    # settimeout() changes O_NONBLOCK on the shared delegated descriptor, including the
    # launcher's copy later inherited by the managed CLI. Leave that stream blocking.
    s = socket.socket(fileno=int(sys.argv[2]))
else:
    s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    s.connect(sys.argv[2])
r = s.makefile('rb')
for line in sys.stdin.buffer:
    req = json.loads(line)
    data = json.dumps(req, separators=(',', ':')).encode() + b'\n'
    start = time.monotonic_ns()
    s.sendall(data)
    reply = r.readline(4 * 1024 * 1024)
    elapsed = time.monotonic_ns() - start
    if not reply.endswith(b'\n'):
        raise RuntimeError('missing or oversized RPC reply')
    print(json.dumps({'elapsed_ns': elapsed, 'reply': json.loads(reply)}), flush=True)
'''


def require(condition, message):
    if not condition:
        raise DemoError(message)


def count_env(name, default):
    try:
        value = int(os.environ.get(name, default))
    except ValueError as e:
        raise DemoError(f'{name} must be a positive integer') from e
    require(value > 0, f'{name} must be a positive integer')
    return value


def stats(values):
    require(bool(values) and all(isinstance(v, int) and v > 0 for v in values), 'invalid samples')
    ordered = sorted(values)
    return {'samples': values, 'count': len(values), **{
        f'p{p}': ordered[math.ceil(p * len(ordered) / 100) - 1] for p in (50, 95, 99)}}


def comparison(standalone, managed):
    """Difference of independently summarized distributions, not a paired causal estimate."""
    result = {}
    for p in ('p50', 'p95', 'p99'):
        a, b = standalone[p], managed[p]
        result[p] = {'standalone': a, 'managed': b, 'delta': b - a, 'ratio': b / a}
    return result


def rss(pid):
    for line in Path(f'/proc/{pid}/status').read_text().splitlines():
        if line.startswith('VmRSS:'):
            parts = line.split()
            require(len(parts) == 3 and parts[2] == 'kB', f'unexpected VmRSS for {pid}')
            value = int(parts[1]) * 1024
            require(value > 0, f'empty VmRSS for {pid}')
            return value
    raise DemoError(f'no VmRSS for process {pid}')


class Rpc:
    def __init__(self, demo, role, version, fd=None, path=None):
        require((fd is None) != (path is None), 'RPC needs exactly one endpoint')
        self.version = version
        self.next_id = 0
        argv = ['/usr/bin/python3', '-I', '-u', '-c', BRIDGE,
                'fd' if fd is not None else 'path', str(fd if fd is not None else path)]
        self.proc = demo.spawn(role, argv, pass_fd=fd,
                               env=demo.agent_env() if role == 'agent' else demo.operator_env(),
                               cwd=demo.home if role == 'agent' else demo.op_dir,
                               stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                               text=True, bufsize=1)

    def call(self, method, params=None, error=None):
        self.next_id += 1
        ident = f'bench-{self.next_id}'
        req = {'v': self.version, 'id': ident, 'method': method, 'params': params or {}}
        try:
            self.proc.stdin.write(json.dumps(req) + '\n')
            self.proc.stdin.flush()
            if not select.select([self.proc.stdout], [], [], 300)[0]:
                self.proc.kill()
                raise DemoError(f'{method}: RPC timed out')
            line = self.proc.stdout.readline()
            if not line:
                raise DemoError(f'{method}: RPC bridge closed: {self.proc.stderr.read()[:1000]}')
            answer = json.loads(line)
        except (BrokenPipeError, OSError, ValueError) as e:
            raise DemoError(f'{method}: RPC bridge failed: {e}') from e
        reply = answer['reply']
        require(reply.get('id') == ident and reply.get('v') == self.version, f'{method}: uncorrelated reply {reply}')
        if error is not None:
            require(reply.get('ok') is False and reply.get('error', {}).get('code') == error,
                    f'{method}: expected {error}, got {reply}')
            return answer['elapsed_ns'], reply['error']
        require(reply.get('ok') is True, f'{method} refused: {reply}')
        return answer['elapsed_ns'], reply['result']

    def close(self):
        if self.proc.stdin:
            self.proc.stdin.close()
        try:
            self.proc.wait(timeout=10)
        except subprocess.TimeoutExpired:
            self.proc.kill()
            self.proc.wait()
        for stream in (self.proc.stdout, self.proc.stderr):
            if stream:
                stream.close()


def values_ok(rpc, kind):
    _, page = rpc.call('state', {'path': 'ps', 'offset': 32767, 'limit': 1})
    value = page['value']
    require(value['len'] == 32768 and value['items'][0]['value'] == dict.fromkeys('abcd', 32767),
            f'corrupt arena: {value}')
    _, marker = rpc.call('state', {'path': 'marker'})
    require(marker['value'] == (73 if kind == 'code_only' else 0), 'wrong marker after patch or restore')
    if kind == 'migrating':
        _, revision = rpc.call('state', {'path': 'revision'})
        require(revision['value'] == 17, 'migration did not preserve the new field')


class Benchmark(Demo):
    def cli(self, args):
        env = self.operator_env()
        env.update(AGENTLANG_HOST=os.path.join(self.bin, 'agentlang-host'),
                   AGENTLANG_RUNTIME_DIR=os.path.join(self.op_dir, 'standalone-run'))
        start = monotonic_ns()
        proc = self.spawn('operator', [os.path.join(self.bin, 'agentlang'), '--json', *map(str, args)],
                          env=env, cwd=self.op_dir, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
        out, err = Client.communicate(proc, timeout=300)
        elapsed = monotonic_ns() - start
        try:
            reply = json.loads(out)
        except ValueError as e:
            raise DemoError(f'standalone CLI returned invalid JSON: {out[:1000]} {err[:1000]}') from e
        require(proc.returncode == 0 and reply.get('ok') is True,
                f'standalone CLI {args[0]} failed: {reply} {err[:1000]}')
        return elapsed, reply['result']

    def start_standalone(self, seed_so, store, restore=False):
        args = ['run', 'counter' if restore else seed_so, '--detach', f'--store={store}', '--step-deadline-ms', '200',
                '--mem-limit', '67108864', '--on-fault', 'park']
        if restore:
            args.append('--restore')
        elapsed, info = self.cli(args)
        require(info['cell_name'] == 'counter' and info['pid'] > 0, f'bad standalone ready: {info}')
        return elapsed, info

    def stop_standalone(self, info):
        if info is None:
            return
        client = None
        try:
            client = Rpc(self, 'operator', 1, path=info['socket'])
            client.call('shutdown')
            client.close()
            client = None
            deadline = time.monotonic() + 120
            while not gone(info['pid']):
                require(time.monotonic() < deadline, 'standalone host did not exit')
                time.sleep(0.01)
        finally:
            try:
                if client:
                    client.close()
            finally:
                if not gone(info['pid']):
                    try:
                        os.kill(info['pid'], signal.SIGKILL)
                    except ProcessLookupError:
                        pass
                    deadline = time.monotonic() + 10
                    while not gone(info['pid']) and time.monotonic() < deadline:
                        time.sleep(0.01)
                    require(gone(info['pid']), 'standalone host survived cleanup')

    def host_pid(self):
        hosts = [pid for pid, (comm, state) in descendants(self.daemon['pid']).items()
                 if comm == 'agentlang-host' and state != 'Z']
        require(len(hosts) == 1, f'expected one managed host, found {hosts}')
        return hosts[0]

    def sample(self, kind, rpc_count):
        standalone = baseline = None
        clients = []
        stores = [Path(self.store), Path(self.store_fs, 'standalone'), Path(self.store_fs, 'baseline')]
        try:
            self.start_daemon(initial=True)
            g = Client(self)
            params = g.patch(PATCH if kind == 'code_only' else MIGRATE, nonce='00' * 16)
            artifacts = Path(self.store, 'cell/artifacts')
            before = set(artifacts.glob('*/cell.so'))
            require(len(before) == 1, f'expected one seed artifact, found {len(before)}')
            seed_so = next(iter(before))
            _, standalone = self.start_standalone(seed_so, stores[1])
            _, baseline = self.start_standalone(seed_so, stores[2])
            agent = Rpc(self, 'agent', 2, fd=self.daemon['agent_end'].fileno())
            host = Rpc(self, 'operator', 1, path=standalone['socket'])
            operator = Rpc(self, 'operator', 2, path=os.path.join(self.runtime, 'operator.sock'))
            clients += [agent, host, operator]
            _, sh = host.call('inspect', {'brief': True})
            _, mh = agent.call('inspect')
            require(sh['ir_hash'] == mh['ir_hash'] == params['base_ir_hash'], 'seed hashes differ')
            _, initial = agent.call('state', {'path': 'marker'})
            require(initial['value'] == 0, 'not a fresh seed')
            memory = {'standalone_host': rss(standalone['pid']), 'managed_host': rss(self.host_pid()),
                      'managed_daemon': rss(self.daemon['pid'])}
            memory['managed_total'] = memory['managed_host'] + memory['managed_daemon']
            measured = {'standalone': {}, 'managed': {}}
            # Warm the same persistent connections before recording distributions.
            for method, args in [('state', {'path': 'marker'}), ('inspect', {})]:
                host_args = {'brief': True} if method == 'inspect' else args
                for _ in range(5):
                    host.call(method, host_args)
                    agent.call(method, args)
                endpoints = [('standalone', host, host_args), ('managed', agent, args)]
                for label, _, _ in endpoints:
                    measured[label][method] = []
                for index in range(rpc_count):
                    # Alternate order to reduce drift between the two distributions.
                    for label, rpc, arguments in (endpoints if index % 2 == 0 else reversed(endpoints)):
                        elapsed, result = rpc.call(method, arguments)
                        if method == 'state':
                            require(result['value'] == 0, 'state RPC returned the wrong marker')
                        else:
                            require(result['ir_hash'] == params['base_ir_hash'], 'inspect RPC returned the wrong hash')
                        measured[label][method].append(elapsed)
            # The managed agent/operator protocol has no tick method (§8.5.1). Check that
            # it is refused rather than timing the error as if it were a dispatched tick.
            agent.call('tick', {'count': 1}, error='E_UNKNOWN_METHOD')
            _, paused = host.call('pause')
            tick = paused['tick']
            for _ in range(5):
                _, result = host.call('tick', {'count': 1})
                tick += 1
                require(result['ticks_run'] == 1 and result['tick'] == tick, 'tick warmup did not advance')
            times = []
            for _ in range(rpc_count):
                elapsed, result = host.call('tick', {'count': 1})
                tick += 1
                require(result['ticks_run'] == 1 and result['tick'] == tick, 'tick did not advance')
                times.append(elapsed)
            measured['standalone']['tick'] = times
            host.call('resume')

            log = Path(self.daemon['log'])
            offset = log.stat().st_size
            start = monotonic_ns()
            receipt = g.agent('submit', params)['result']
            submit_ns = monotonic_ns() - start
            with log.open('rb') as f:
                f.seek(offset)
                phases = [line.split() for line in f if line.startswith(b'bench ')]
            require([p[1] for p in phases] == [b'build_ns', b'host_ns'],
                    'expected one build and one host patch; use --features al-cli/bench-managed')
            phase = {p[1].decode(): int(p[2]) for p in phases}
            require(0 < phase['build_ns'] and 0 < phase['host_ns'] and sum(phase.values()) <= submit_ns,
                    'inconsistent managed clocks')
            require(receipt['status'] == 'committed' and receipt['generation'] == 2, 'managed patch did not commit')
            after = set(artifacts.glob('*/cell.so')) - before
            require(len(after) == 1, f'expected one committed patch artifact, found {len(after)}')
            patch_so = next(iter(after))
            manifest = json.loads((patch_so.parent / 'manifest.json').read_text())
            require(manifest['ir_hash'] != params['base_ir_hash'], 'patch did not change program identity')
            patch_params = {'so_path': str(patch_so), 'ir_hash': manifest['ir_hash'],
                            'base_ir_hash': params['base_ir_hash'], 'probation_ticks': 1,
                            'deadline_ms': 200, 'snapshot': 'full', 'grant': [], 'note': 'managed-benchmark'}
            host_ns, patched = host.call('patch', patch_params)
            require(patched['old_gen'] == 1 and patched['new_gen'] == 2
                    and patched['migrated'] == (kind == 'migrating') and patched['probation_ticks'] == 1,
                    f'standalone artifact commit mismatch: {patched}')
            patch_file = Path(self.op_dir, 'benchmark-patch.al')
            patch_file.write_text(params['source'])
            cli_ns, cli_patch = self.cli(['patch', baseline['socket'], patch_file, '--probation-ticks', '1',
                                          '--deadline-ms', '200', '--snapshot', 'full'])
            require(cli_patch['new_gen'] == 2 and cli_patch['migrated'] == (kind == 'migrating')
                    and cli_patch['ir_hash'] == manifest['ir_hash'], 'standalone CLI patch mismatch')
            cli_host = Rpc(self, 'operator', 1, path=baseline['socket'])
            clients.append(cli_host)
            for rpc in (agent, host, cli_host):
                values_ok(rpc, kind)
            ck_host, host_ck = host.call('checkpoint')
            ck_managed, managed_ck = operator.call('checkpoint')
            require(host_ck['bytes'] == managed_ck['bytes'] and host_ck['bytes'] >= 32768 * 32,
                    f'checkpoint size mismatch: {host_ck} {managed_ck}')
            for rpc in clients:
                rpc.close()
            clients.clear()
            self.stop_standalone(baseline)
            baseline = None
            self.stop_standalone(standalone)
            standalone = None
            self.stop_daemon()
            restore_host, standalone = self.start_standalone(seed_so, stores[1], restore=True)
            restored_host = Rpc(self, 'operator', 1, path=standalone['socket'])
            clients.append(restored_host)
            values_ok(restored_host, kind)
            _, after_host = restored_host.call('inspect', {'brief': True})
            require(after_host['ir_hash'] == manifest['ir_hash'] and after_host['tick'] >= host_ck['tick'],
                    'standalone restored wrong generation/tick')
            start = monotonic_ns()
            self.start_daemon(initial=False)
            restore_managed = monotonic_ns() - start
            restored_agent = Rpc(self, 'agent', 2, fd=self.daemon['agent_end'].fileno())
            clients.append(restored_agent)
            values_ok(restored_agent, kind)
            _, after_managed = restored_agent.call('inspect')
            require(after_managed['ir_hash'] == manifest['ir_hash']
                    and after_managed['restored_tick'] >= managed_ck['tick'], 'managed restored wrong generation/tick')
            src = g.agent('source')['result']
            require(src['commit_id'] == receipt['commit_id'] and src['ir_hash'] == manifest['ir_hash'],
                    'managed source did not survive restore')
            require(g.agent('proposal', {'proposal_id': receipt['proposal_id']})['result'] == receipt,
                    'managed receipt did not survive restore')
            return {'rpc': measured, 'rss_bytes': memory, 'checkpoint_bytes': host_ck['bytes'],
                    'base_ir_hash': params['base_ir_hash'], 'candidate_ir_hash': manifest['ir_hash'],
                    'standalone': {'commit_ns': host_ns, 'cli_patch_ns': cli_ns,
                                   'checkpoint_ns': ck_host, 'restore_ns': restore_host},
                    'managed': {'commit_ns': phase['host_ns'], 'build_ns': phase['build_ns'],
                                'cli_patch_ns': submit_ns, 'checkpoint_ns': ck_managed,
                                'restore_ns': restore_managed}}
        finally:
            cleanup_errors = []
            for action in ([client.close for client in clients] +
                           [lambda: self.stop_standalone(baseline),
                            lambda: self.stop_standalone(standalone), self.stop_daemon]):
                try:
                    action()
                except Exception as e:
                    cleanup_errors.append(str(e))
            for store in stores:
                try:
                    if store.exists():
                        shutil.rmtree(store)
                except OSError as e:
                    cleanup_errors.append(str(e))
            if cleanup_errors:
                message = 'cleanup failed: ' + '; '.join(cleanup_errors)
                if sys.exc_info()[0] is not None:
                    print(message, file=sys.stderr, flush=True)
                else:
                    raise DemoError(message)

    def run_demo(self):
        with contextlib.redirect_stdout(sys.stderr):
            self.check_namespace()
            self.provision()
            self.probe_sandbox()
            seed = Path(self.op_dir, 'counter.al')
            seed.unlink()
            seed.write_text(SEED)
            seed.chmod(0o400)
            samples = count_env('MANAGED_BENCH_SAMPLES', 21)
            rpc_count = count_env('MANAGED_BENCH_RPC_SAMPLES', 101)
            rows = {}
            for kind in ('code_only', 'migrating'):
                print(f'benchmark: {kind}: one warmup, {samples} measured samples', file=sys.stderr, flush=True)
                self.sample(kind, min(rpc_count, 5))  # bootstrap, builds, clients and stores warmed
                rows[kind] = [self.sample(kind, rpc_count) for _ in range(samples)]
            logs = list(Path(self.logs).glob('*.log'))
            logs += list(Path(self.op_dir, 'standalone-run').glob('*.log'))
            for path in logs:
                contents = path.read_text(errors='replace')
                for marker in ('ERROR: AddressSanitizer', 'ERROR: LeakSanitizer', 'runtime error:'):
                    require(marker not in contents, f'{path.name}: {marker}')
        # The launcher measures private read-only copies; the original build may change mid-run.
        report = make_report(rows, Path(self.bin, 'agentlang-host'), self.operator[0], self.agent[0])
        report['host']['path'] = str(Path(self.args.host).resolve())
        report['binaries'] = {name: hashlib.sha256(Path(self.bin, name).read_bytes()).hexdigest()
                              for name in ('agentlang', 'agentlangd', 'agentlang-build-job', 'agentlang-build-worker')}
        print(json.dumps(report, sort_keys=True), flush=True)


def make_report(rows, host, operator_uid, agent_uid):
    evidence_path = Path(str(host) + '.evidence.json')
    evidence = json.loads(evidence_path.read_text()) if evidence_path.exists() else None
    cpu = next((line.split(':', 1)[1].strip() for line in Path('/proc/cpuinfo').read_text().splitlines()
                if line.startswith('model name') and ':' in line), None)
    report = {'schema': 'agentlang.managed-boundary-benchmark/v1',
              'host': {'path': str(Path(host).resolve()), 'sha256': hashlib.sha256(Path(host).read_bytes()).hexdigest(),
                       'qualification_libraries': evidence.get('loaded_build_ids') if evidence else None},
              'machine': {'system': platform.system(), 'release': platform.release(),
                          'architecture': platform.machine(), 'cpu_model': cpu,
                          'cpu_affinity': sorted(os.sched_getaffinity(0))},
              'operator_uid': operator_uid, 'agent_uid': agent_uid,
              'state': {'occupied_elements': 32768, 'element_payload_bytes': 32, 'store': 'private quota-limited tmpfs'},
              'percentiles': 'nearest rank; difference of distribution percentiles, not paired samples',
              'notes': {'rpc': 'persistent connection; send through complete reply in client UID',
                        'inspect': 'standalone brief host inspect versus managed service inspect; responses differ',
                        'commit': 'same managed-built artifact, full snapshot, one probation tick, durable stores',
                        'cli_patch': 'standalone local CLI patch versus agent CLI submit through managed sandbox and ledger',
                        'restore': 'standalone CLI run --restore to ready versus managed daemon start to ready',
                        'rss': 'instantaneous VmRSS, host plus daemon; summed mappings can share pages',
                        'tick': 'managed agent/operator endpoints do not expose manual tick (DESIGN.md 8.5.1)'},
              'workloads': {}}
    require(operator_uid != agent_uid and operator_uid != 0 and agent_uid != 0, 'principal UIDs must differ')
    for kind, samples in rows.items():
        require(bool(samples), f'{kind} has no samples')
        bases = {s['base_ir_hash'] for s in samples}
        candidates = {s['candidate_ir_hash'] for s in samples}
        sizes = {s['checkpoint_bytes'] for s in samples}
        require(len(bases) == len(candidates) == len(sizes) == 1, f'{kind} sample inputs changed')
        workload = {'base_ir_hash': bases.pop(), 'candidate_ir_hash': candidates.pop(),
                    'checkpoint_bytes': sizes.pop(),
                    'rpc_ns': {}, 'latency_ns': {}, 'rss_bytes': {}}
        for method in ('state', 'inspect', 'tick'):
            standalone = stats([v for s in samples for v in s['rpc']['standalone'][method]])
            if method == 'tick':
                workload['rpc_ns'][method] = {'standalone': standalone, 'managed': None, 'comparison': None}
            else:
                managed = stats([v for s in samples for v in s['rpc']['managed'][method]])
                workload['rpc_ns'][method] = {'standalone': standalone, 'managed': managed,
                                              'comparison': comparison(standalone, managed)}
        for metric in ('commit_ns', 'cli_patch_ns', 'checkpoint_ns', 'restore_ns'):
            standalone = stats([s['standalone'][metric] for s in samples])
            managed = stats([s['managed'][metric] for s in samples])
            workload['latency_ns'][metric.removesuffix('_ns')] = {
                'standalone': standalone, 'managed': managed, 'comparison': comparison(standalone, managed)}
        workload['latency_ns']['managed_build'] = stats([s['managed']['build_ns'] for s in samples])
        for part in ('standalone_host', 'managed_host', 'managed_daemon', 'managed_total'):
            workload['rss_bytes'][part] = stats([s['rss_bytes'][part] for s in samples])
        workload['rss_bytes']['comparison'] = comparison(workload['rss_bytes']['standalone_host'],
                                                         workload['rss_bytes']['managed_total'])
        report['workloads'][kind] = workload
    return report


if __name__ == '__main__':
    sys.exit(main(Benchmark))
