"""make test-managed: qualify one host in the managed demo's real two-UID namespace."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]
EXAMPLE = ROOT / 'examples/managed-counter'
sys.dont_write_bytecode = True  # the namespace launcher is invoked with -I, not -B
sys.path[:0] = [str(EXAMPLE), str(HERE)]  # -I: import only from these operator-selected paths
from launcher import CELL, Demo, DemoError, main


def qualify():
    report = {'ok': False, 'checks': [], 'scenarios': [],
              'host': os.environ.get('AGENTLANG_HOST') or 'runtime/build/agentlang-host'}
    try:
        for stage, argv in [('build', ['make', '-s', 'build-compiler']),
                            ('namespace', [str(EXAMPLE / 'run.sh'), '--test-managed'])]:
            child = subprocess.run(argv, cwd=ROOT, capture_output=True, text=True)
            for line in child.stdout.splitlines():
                if line.startswith('CHECK '):
                    report['checks'].append(line[6:])
                elif line.startswith('SCENARIO '):
                    report['scenarios'].append(line[9:])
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

    def process(self, role, argv):
        agent = role == 'agent'
        return self.spawn(role, argv, pass_fd=self.daemon['agent_end'].fileno() if agent else None,
                          env=self.agent_env() if agent else self.operator_env(),
                          cwd=self.home if agent else self.op_dir, stdin=subprocess.PIPE,
                          stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)

    def cli(self, role, method):
        if role == 'agent':
            argv = [os.path.join(self.kit, 'agentlang'), '--json', 'managed', '--fd', str(self.daemon['agent_end'].fileno())]
        else:
            argv = [os.path.join(self.bin, 'agentlang'), '--json', 'operator', '--socket',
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
    def run_demo(self):
        import array_extents, boundary, recovery, limits, navigation, prepared, projects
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
        g.check('production host qualification record', Path(self.bin, 'agentlang-host.profile').stat().st_size > 0)
        for scenario in (boundary, limits, recovery, projects, array_extents, prepared, navigation):
            self.store = os.path.join(self.store_fs, scenario.__name__)
            self.cell, self.seed = CELL, os.path.join(self.op_dir, 'counter.al')
            if hasattr(scenario, 'prepare'):
                scenario.prepare(g)  # an operator-selected seed for this scenario's fresh store
            self.start_daemon(initial=True)
            scenario.run(g)
            self.stop_daemon()
            print('SCENARIO ' + scenario.__name__, flush=True)
        for path in Path(self.logs).glob('*.log'):
            text = path.read_text(errors='replace')
            for marker in ('ERROR: AddressSanitizer', 'ERROR: LeakSanitizer', 'runtime error:'):
                if marker in text:
                    raise DemoError(f'{path.name}: {text[text.index(marker):][:1200]}')
        g.check('all scenarios completed', True)


if __name__ == '__main__':
    sys.exit(main(Suite) if len(sys.argv) > 1 else qualify())
