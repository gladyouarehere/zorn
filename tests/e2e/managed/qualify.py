"""make test-managed: qualify one host in the managed demo's real two-UID namespace."""
from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager, nullcontext
import json
import os
from pathlib import Path
import select
import shutil
import socket
import subprocess
import sys
import tempfile
import threading
import time

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]
EXAMPLE = ROOT / 'examples/managed-counter'
sys.dont_write_bytecode = True  # the namespace launcher is invoked with -I, not -B
sys.path[:0] = [str(EXAMPLE), str(HERE)]  # -I: import only from these operator-selected paths
from launcher import CELL, Demo, DemoError, descendants, main


def qualify():
    report = {'ok': False, 'checks': [], 'scenarios': [], 'large_phases': [],
              'host': os.environ.get('ZORN_HOST') or 'runtime/build/zorn-host'}
    try:
        for stage, argv in [('build', ['make', '-s', 'build-compiler']),
                            ('namespace', [str(EXAMPLE / 'run.sh'), '--test-managed'])]:
            child = subprocess.run(argv, cwd=ROOT, capture_output=True, text=True)
            for line in child.stdout.splitlines():
                if line.startswith('CHECK '):
                    report['checks'].append(line[6:])
                elif line.startswith('SCENARIO '):
                    report['scenarios'].append(line[9:])
                elif line.startswith('PHASE '):
                    report['large_phases'].append(json.loads(line[6:]))
            if child.returncode:
                raise DemoError(f'{stage} ({child.returncode}): {(child.stdout + child.stderr)[-6000:]}')
        if not report['checks'] or report['checks'][-1] != 'all scenarios completed':
            raise DemoError('no completed qualification transcript')
        report['ok'] = True
    except (OSError, DemoError) as e:
        report['error'] = str(e)
    report['passed'] = len(report['checks'])
    print(json.dumps(report), flush=True)
    return int(not report['ok'])


class Client:
    def __init__(self, demo):
        self.demo = demo

    def __getattr__(self, name):
        return getattr(self.demo, name)

    def check(self, name, condition, **observed):
        if not condition:
            raise DemoError(f'{name}: {json.dumps(observed, sort_keys=True)}' if observed else name)
        print('CHECK ' + name, flush=True)

    @contextmanager
    def phase(self, name):
        metrics = dict(phase=name, agent_wire_bytes=0, max_agent_message_bytes=0, peak_rss_bytes=0)
        stop = threading.Event()

        def sample():
            # Include the launcher (pack/oracle), both principals, host and sandbox descendants.
            rss = 0
            for pid in (os.getpid(), *descendants(os.getpid())):
                try:
                    rss += int(Path(f'/proc/{pid}/statm').read_bytes().split()[1])
                except (FileNotFoundError, ProcessLookupError):
                    pass  # child exited between enumeration and measurement
            metrics['peak_rss_bytes'] = max(metrics['peak_rss_bytes'], rss * os.sysconf('SC_PAGE_SIZE'))


        def monitor():
            while not stop.wait(0.05):
                sample()

        start = time.monotonic_ns()
        self.demo.active_metrics = metrics
        sample()
        with ThreadPoolExecutor(max_workers=1) as pool:
            sampler = pool.submit(monitor)
            try:
                yield metrics
            finally:
                stop.set()
                sampler.result()
                self.demo.active_metrics = None
                metrics['duration_ns'] = time.monotonic_ns() - start
                print('PHASE ' + json.dumps(metrics), flush=True)

    def process(self, role, argv):
        agent = role == 'agent'
        return self.spawn(role, argv, pass_fd=self.daemon['agent_end'].fileno() if agent else None,
                          env=self.agent_env() if agent else self.operator_env(),
                          cwd=self.home if agent else self.op_dir, stdin=subprocess.PIPE,
                          stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)

    def cli(self, role, method):
        if role == 'agent':
            argv = [os.path.join(self.kit, 'zorn'), '--json', 'managed', '--fd', str(self.daemon['agent_end'].fileno())]
        else:
            argv = [os.path.join(self.bin, 'zorn'), '--json', 'operator', '--socket',
                    os.path.join(self.runtime, 'operator.sock')]
        return self.process(role, [*argv, method])

    @staticmethod
    def communicate(proc, stdin=None, timeout=60):
        try:
            return proc.communicate(stdin, timeout=timeout)
        except subprocess.TimeoutExpired as e:
            raise DemoError(f'{proc.args[-1]} timed out') from e
        finally:
            if proc.poll() is None:
                proc.kill()
                proc.wait()
            for pipe in (proc.stdin, proc.stdout, proc.stderr):
                if pipe is not None:
                    pipe.close()

    @staticmethod
    def result(proc, params, rc):
        out, err = Client.communicate(proc, json.dumps(params) if params is not None else None)
        if proc.returncode != rc:
            raise DemoError(f'{proc.args[-1]}: expected exit {rc}, got {proc.returncode}: {out[:1500]} {err[:500]}')
        return json.loads(out)

    def agent(self, method, params=None, rc=0):
        return self.result(self.cli('agent', method), params or {}, rc)

    def operator_call(self, method, params=None, rc=0):
        return self.result(self.cli('operator', method), params or {}, rc)

    def wire(self, method, params, v=2):
        # Exercise the endpoint itself, including methods the release CLI rejects locally.
        argv = ['/usr/bin/python3', '-I', '-c',
                'import os,sys; f=os.fdopen(int(os.environ["AGENT_FD"]),"r+b",buffering=0); '
                'f.write(sys.stdin.buffer.read()+b"\\n"); sys.stdout.buffer.write(f.readline(1<<20))']
        reply = self.result(self.process('agent', argv), {'v': v, 'id': 'probe', 'method': method, 'params': params}, 0)
        if reply['id'] != 'probe' or reply['v'] != 2:
            raise DemoError('uncorrelated wire reply')
        return reply

    def facts(self):
        head = self.agent('inspect')['result']
        return tuple(head[k] for k in ('commit_id', 'ir_hash', 'granted', 'state_type_hash'))

    def patch(self, template, nonce=None):
        commit, ir, _, layout = self.facts()
        text = template.replace('@BASE@', ir).replace('@STATE@', layout)
        text = text.replace('{{ir_hash}}', ir).replace('{{type_hash:CounterState}}', layout)
        params = dict(base_commit=commit, base_ir_hash=ir, source=text)
        if nonce is not None:
            params['nonce'] = nonce
        return params


class Suite(Demo):
    large_env = None
    active_metrics = None
    wire_thread = None

    def operator_env(self):
        return {**super().operator_env(), **(self.large_env or {})}

    def start_daemon(self, initial):
        super().start_daemon(initial)
        if self.large_env is None:
            return
        service = self.daemon['agent_end']
        self.daemon['agent_end'], relay = socket.socketpair()
        self.wire_thread = threading.Thread(target=self.count_stream, args=(service, relay))
        self.wire_thread.start()

    def count_stream(self, service, relay):
        # Count actual NDJSON in both directions. Never decode, log or retain the payload.
        with service, relay:
            peers = {service: relay, relay: service}
            partial = {service: 0, relay: 0}
            while peers:
                for src in select.select(list(peers), [], [])[0]:
                    data = src.recv(65536)
                    if not data:
                        peers.pop(src).shutdown(socket.SHUT_WR)
                        continue
                    metrics = self.active_metrics
                    if metrics is not None:
                        metrics['agent_wire_bytes'] += len(data)
                    start = 0
                    while (end := data.find(b'\n', start)) != -1:
                        length = partial[src] + end - start
                        if metrics is not None:
                            metrics['max_agent_message_bytes'] = max(metrics['max_agent_message_bytes'], length)
                        partial[src] = 0
                        start = end + 1
                    partial[src] += len(data) - start
                    peers[src].sendall(data)

    def stop_daemon(self, *args, **kwargs):
        try:
            super().stop_daemon(*args, **kwargs)
        finally:
            if self.wire_thread is not None:
                self.wire_thread.join(timeout=5)
                if self.wire_thread.is_alive():
                    raise DemoError('delegated stream did not close')
                self.wire_thread = None

    def run_demo(self):
        import array_extents, boundary, large_program, recovery, limits, navigation, prepared, projects
        self.check_namespace()
        g = Client(self)
        # Failed admission must not clean up files the launcher did not create.
        with tempfile.NamedTemporaryFile(dir=self.work) as keep:
            try:
                self.provision()
            except DemoError:
                self.cleanup()
            else:
                raise DemoError('accepted a nonempty workspace')
            g.check('refused launch preserves existing workspace', Path(keep.name).is_file())
        self.provision()
        self.probe_sandbox()
        g.check('production host qualification record', Path(self.bin, 'zorn-host.profile').stat().st_size > 0)
        for scenario in (large_program, boundary, limits, recovery, projects, array_extents, prepared, navigation):
            self.large_env = {'ZORN_MANAGED_WIRE': '3'} if scenario is large_program else None
            self.store = os.path.join(self.store_fs, scenario.__name__)
            self.cell, self.seed = CELL, os.path.join(self.op_dir, 'counter.zorn')
            if hasattr(scenario, 'prepare'):
                scenario.prepare(g)  # an operator-selected seed for this scenario's fresh store
            with g.phase('bootstrap') if scenario is large_program else nullcontext():
                self.start_daemon(initial=True)
            scenario.run(g)
            self.stop_daemon()
            if scenario is large_program:
                shutil.rmtree(self.store)  # return its quota before running the legacy controls
            print('SCENARIO ' + scenario.__name__, flush=True)
        for path in Path(self.logs).glob('*.log'):
            text = path.read_text(errors='replace')
            for marker in ('ERROR: AddressSanitizer', 'ERROR: LeakSanitizer', 'runtime error:'):
                if marker in text:
                    raise DemoError(f'{path.name}: {text[text.index(marker):][:1200]}')
        g.check('all scenarios completed', True)


if __name__ == '__main__':
    sys.exit(main(Suite) if len(sys.argv) > 1 else qualify())
