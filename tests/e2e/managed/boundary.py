"""Public authority, actual build-worker isolation, read-only verify and scoped grants."""
import hashlib
import json
import os
from pathlib import Path
import secrets
import stat
import tempfile
import time

from launcher import descendants


def proposal(params):
    body = dict(params, zorn='proposal/v1', cell='counter')
    data = json.dumps(body, separators=(',', ':'), sort_keys=True, ensure_ascii=False).encode()
    return {'proposal_id': hashlib.sha256(data).hexdigest()}


def observed_build(g, params):
    """Observe the real worker while it waits for cc; never substitute a test compiler."""
    proc = g.cli('agent', 'submit')
    try:
        proc.stdin.write(json.dumps(params))
        proc.stdin.close()
        proc.stdin = None
        deadline = time.monotonic() + 15
        daemon = Path('/proc', str(g.daemon['pid']))
        while proc.poll() is None and time.monotonic() < deadline:
            for pid, (comm, _) in descendants(g.daemon['pid']).items():
                if comm != 'worker':
                    continue
                p = Path('/proc', str(pid))
                try:
                    root = p / 'root'
                    if (p / 'cmdline').read_bytes().split(b'\0')[0] != b'/run/zorn/worker':
                        continue
                    fds = [os.readlink(fd) for fd in (p / 'fd').iterdir()]
                    separate = all(not (p / 'ns' / ns).samefile(daemon / 'ns' / ns) for ns in ('pid', 'net', 'mnt', 'user'))
                    scratch = os.statvfs(root / 'job')
                    confined = all(not (root / path.lstrip('/')).exists() for path in
                                   [g.store, g.runtime, g.args.operator_home])
                    readonly = os.statvfs(root / 'usr').f_flag & os.ST_RDONLY
                except (FileNotFoundError, ProcessLookupError):
                    continue  # process/temporary file descriptor closed during sampling
                g.check('live build worker: isolated namespaces, read-only tools, bounded scratch, no private paths or socket FDs',
                        separate and readonly and confined and scratch.f_blocks * scratch.f_frsize == 64 << 20
                        and len(fds) >= 3 and not any(fd.startswith('socket:') for fd in fds))
                return g.result(proc, None, 0)['result']
            time.sleep(.002)
        raise RuntimeError('no live production worker observed; isolation was not qualified')
    finally:
        if proc.poll() is None:
            proc.kill()
        proc.wait()


def run(g):
    state = lambda: g.agent('state')['result']['value']
    facts = g.facts()
    def unchanged(label, head, before):
        now = state()
        g.check(label, g.facts() == head and now['count'] >= before['count'] and
                {**now, 'count': 0} == {**before, 'count': 0})

    files = [Path(g.store, name) for name in ('control/ledger.ndjson', 'cell/journal.ndjson')]
    def journals():
        return [p.read_bytes() for p in files]

    def template(name):
        return Path(g.args.example, 'patch_' + name + '.zorn').read_text()

    sock = Path(g.runtime, 'operator.sock')
    g.check('private operator socket, runtime and store', stat.S_ISSOCK(sock.stat().st_mode) and
            [stat.S_IMODE(p.stat().st_mode) for p in [sock, sock.parent, Path(g.store)]] == [0o600, 0o700, 0o700])
    host, = [pid for pid, (name, _) in descendants(g.daemon['pid']).items() if name == 'zorn-host']
    cmd = Path('/proc', str(host), 'cmdline').read_bytes().split(b'\0')
    private = Path('/proc', str(host), 'fd', cmd[cmd.index(b'--control-fd') + 1].decode())
    listeners = [line.split()[-1] for line in Path('/proc/net/unix').read_text().splitlines() if g.work + '/' in line]
    g.check('private host control FD; no standalone listener or discovery file', stat.S_ISSOCK(private.stat().st_mode)
            and listeners == [str(sock)] and not list(Path(g.runtime).rglob('*.json')))
    before, initial = state(), journals()
    # The demo performs real access checks as the agent (store, operator socket, discovery and process permissions).
    g.agent_step('isolation', str(sock), g.store, str(g.daemon['pid']))
    with tempfile.TemporaryFile() as unrelated:
        os.set_inheritable(unrelated.fileno(), True)
        proc = g.process('agent', ['/usr/bin/python3', '-I', '-c',
            'import json,os,stat; fd=int(os.environ["AGENT_FD"]); '
            'print(json.dumps([os.getuid(),os.getgroups(),stat.S_ISSOCK(os.fstat(fd).st_mode),'
            '[i for i in os.listdir("/proc/self/fd") if int(i) not in (0,1,2,fd) and os.path.exists("/proc/self/fd/"+i)]]))'])
    g.check('agent has distinct non-root UID, no groups, only stdio and delegated socket',
            g.result(proc, None, 0) == [g.demo.agent[0], [], True, []] and 0 not in (g.demo.agent[0], g.operator[0])
            and g.demo.agent[0] != g.operator[0])
    g.check('legacy frame refused', g.wire('inspect', {}, v=1)['error']['code'] == 'E_BAD_REQUEST')
    for method in ('patch', 'exec', 'eval', 'approve', 'checkpoint', 'restart'):
        g.check('agent endpoint refuses ' + method, g.wire(method, {})['error']['code'] == 'E_UNKNOWN_METHOD')
    source = g.agent('source')['result']
    g.check('canonical source belongs to live seed', (source['commit_id'], source['ir_hash']) == facts[:2]
            and 'cell counter' in source['text'] and facts[2] == [])
    params = g.patch(template('migrate'), secrets.token_hex(16))
    checked = g.agent('verify', {k:v for k,v in params.items() if k != 'nonce'})['result']
    query = proposal(params)
    unknown = g.agent('proposal', query, rc=4)['error']
    g.check('verify creates no receipt, journal entry or grant', checked['added_caps'] == [] and
            unknown['details']['reason'] == 'unknown_proposal' and journals() == initial)
    # Exhaust only this throwaway mount. Never fill an unbounded or shared filesystem.
    if not os.path.ismount(g.store_fs):
        raise RuntimeError('store has no private quota mount')
    with tempfile.TemporaryFile(dir=g.store_fs) as fill:
        fs = os.fstatvfs(fill.fileno())
        if not 0 < fs.f_blocks * fs.f_frsize <= 64 << 20:
            raise RuntimeError('qualification requires a store quota of at most 64 MiB')
        os.posix_fallocate(fill.fileno(), 0, fs.f_bavail * fs.f_frsize)
        refused = g.agent('submit', params, rc=4)['error']
        g.check('exhausted audit quota refuses publication', refused['code'] == 'E_STORE_WRITE')
    g.check('no receipt or durable mutation on full store', journals() == initial and
            g.agent('proposal', query, rc=4)['error']['details']['reason'] == 'unknown_proposal')
    unchanged('denied access and verify preserve live state and head', facts, before)
    migrated = observed_build(g, params)
    head = g.facts()
    g.check('verified migration committed its candidate, receipt and changed layout',
            migrated['status'] == 'committed' and migrated['proposal_id'] == query['proposal_id'] and
            migrated['commit_id'] == head[0] > facts[0] and head[1] == checked['ir_hash'] and head[2] == []
            and head[3] != facts[3] and state()['multiplier'] == 2 and g.agent('proposal', query)['result'] == migrated)
    g.stop_daemon()
    g.start_daemon(initial=False)
    g.check('migration state, head and receipt survive reopen', g.facts() == head and state()['multiplier'] == 2
            and g.agent('proposal', query)['result'] == migrated)

    before = state()
    attempts = {}
    for cap in ('clock', 'log'):
        request = g.patch(template(cap), secrets.token_hex(16))
        comment = '// review: café\tand line ending\n'
        if cap == 'clock':
            request['source'] = comment + request['source']
        ref = proposal(request)
        pending = g.agent('submit', request)['result']
        review = g.operator_call('review', ref)['result']
        candidate = g.agent('verify', {k:v for k,v in request.items() if k != 'nonce'})['result']
        g.check(cap + ' approval scoped to exact text, base and candidate', pending == {**ref, 'status': 'pending'}
                and g.agent('proposal', ref)['result'] == pending and review == dict(cell='counter',
                source=request['source'], base_commit=head[0], base_ir_hash=head[1], candidate_ir_hash=candidate['ir_hash'],
                added_caps=[cap], decision='pending'))
        wrong = proposal(dict(request, nonce=secrets.token_hex(16)))
        g.check(cap + ' approval with another nonce refused',
                g.operator_call('approve', wrong, rc=4)['error']['details']['reason'] == 'unknown_proposal')
        unchanged(cap + ' pending and wrong approval preserve head and state', head, before)
        if cap == 'clock':
            display = g.operator_step('review', ref['proposal_id'])
            g.check('operator displays submitted text without interpreting its control characters',
                    '  | ' + json.dumps(comment) in display and comment not in display)
            denied = g.operator_call('deny', ref, rc=4)['error']
            receipt = g.agent('proposal', ref)['result']
            g.check('clock denial is terminal', denied['code'] == 'E_CAP_NOT_GRANTED' and receipt['status'] == 'denied'
                    and g.operator_call('approve', ref, rc=4)['error']['code'] == denied['code'])
            unchanged('denial preserves head, state and grants', head, before)
        else:
            receipt = g.operator_call('approve', ref)['result']
            g.check('next approved patch commits exactly log', g.facts() == (receipt['commit_id'], candidate['ir_hash'], ['log'], head[3])
                    and receipt['status'] == 'committed' and receipt['commit_id'] > head[0] and state()['multiplier'] == 2)
        attempts[ref['proposal_id']] = receipt
    final = g.facts()
    g.stop_daemon()
    g.start_daemon(initial=False)
    g.check('both decisions, exact grants and migrated state are durable', g.facts() == final and state()['multiplier'] == 2
            and all(g.agent('proposal', {'proposal_id': i})['result'] == r for i, r in attempts.items()))
