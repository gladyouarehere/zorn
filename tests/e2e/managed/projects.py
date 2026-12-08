"""Source-only project editing and capability approval under the two real UIDs (DESIGN.md §10.1).

The operator packs the work-queue project and bootstraps the service from the ordinary canonical
`.zorn`. The agent keeps its own copy of the members in a workspace only it can read. For every
change it saves one managed `source` reply, edits a member, derives the patch offline with
`zorn diff` and sends only that patch text with the saved `(commit_id, ir_hash)` pair.
"""
import hashlib
import json
import os
from pathlib import Path
import secrets
import shutil
import subprocess
import time

from launcher import descendants

CELL = 'work_queue'
EXAMPLE = Path(__file__).resolve().parents[3] / 'examples/work-queue'
ORACLE = Path(__file__).resolve().parents[3] / 'tests/projects/work_queue/expected.zorn'
SEED_HASH = '2e5dc5bfcd2a632ecd557808061b7ce5096e2482fc119b790ada565a691ce2c6'

STEP_SEED = 'fn work_queue.step(inout _s: QueueState, _dt: f64) -> void {}\n'
# Ordinary edit: the step queues job 101 whenever the queue is empty (the seed's step does nothing).
STEP_FILL = '''fn work_queue.step(inout s: QueueState, _dt: f64) -> void {
    if s.len == 0usize {
        let _queued: bool = queue_push(inout s, 101);
    }
}
'''
# Declared capability: the step queues job 202 while fewer than two jobs wait and logs it.
STEP_LOG = '''extern "C" fn zorn_log_i64(v: i64) caps [log] -> void;

fn work_queue.step(inout s: QueueState, _dt: f64) caps [log] -> void {
    if s.len < 2usize {
        if queue_push(inout s, 202) {
            zorn_log_i64(202);
        }
    }
}
'''
# The reference edit of examples/work-queue/README.md (job ids must be positive).
PUSH_OLD = '''/// queue is full; the refusal is counted in `rejected`.
fn queue_push(inout q: QueueState, job: i64) -> bool {
'''
PUSH_NEW = '''/// queue is full; the refusal is counted in `rejected`. Job ids are positive: 0 marks a free
/// slot, so a job id of 0 or below is refused without being counted.
fn queue_push(inout q: QueueState, job: i64) -> bool {
    if job <= 0 {
        return false;
    }
'''
LOCAL_AUTHORITY = {'grant', 'granted', 'commit_id', 'proposal_id', 'receipt', 'nonce', 'status', 'generation'}


def members():
    manifest = json.loads((EXAMPLE / 'queue.zornproj').read_text())
    return ['queue.zornproj', *manifest['sources']]


def copy_project(dest, uid, gid, dir_mode, file_mode):
    for name in members():
        target = Path(dest, name)
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(EXAMPLE / name, target)
    for root, dirs, files in os.walk(dest):
        for name in dirs:
            os.chown(os.path.join(root, name), uid, gid)
            os.chmod(os.path.join(root, name), dir_mode)
        for name in files:
            os.chown(os.path.join(root, name), uid, gid)
            os.chmod(os.path.join(root, name), file_mode)
    os.chown(dest, uid, gid)
    os.chmod(dest, dir_mode)


def prepare(g):
    """The operator packs the project it reviewed and bootstraps from the canonical `.zorn`."""
    demo = g.demo
    project = Path(demo.op_dir, 'work-queue')
    copy_project(project, *demo.operator, 0o700, 0o400)
    # The agent's kit receives a read-only copy of the members, never an operator path.
    copy_project(Path(demo.kit, 'work-queue'), *demo.operator, 0o755, 0o444)
    packed = g.result(g.process('operator', [demo.bin + '/zorn', '--json', 'pack', 'work-queue/queue.zornproj']),
                      None, 0)['result']
    seed = Path(demo.op_dir, 'work_queue.zorn')
    shell = g.process('operator', ['/bin/sh', '-c', 'umask 077 && exec "$ZORN" pack work-queue/queue.zornproj > work_queue.zorn'])
    g.communicate(shell)
    oracle = ORACLE.read_text()
    g.check('operator packs the project into the independent single-file oracle',
            shell.returncode == 0 and packed['text'] == oracle and seed.read_bytes() == oracle.encode()
            and packed['ir_hash'] == SEED_HASH and seed.stat().st_uid == demo.operator[0]
            and seed.stat().st_mode & 0o077 == 0)
    demo.cell, demo.seed = CELL, str(seed)


class Agent:
    """Offline steps of the agent: its UID and home, without the delegated stream."""

    def __init__(self, g):
        self.g = g
        self.env = {k: v for k, v in g.agent_env().items() if k != 'AGENT_FD'}

    def run(self, argv, stdin=None):
        proc = self.g.spawn('agent', argv, env=self.env, cwd=self.g.home, stdin=subprocess.PIPE,
                            stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
        out, err = self.g.communicate(proc, stdin, timeout=120)
        return proc.returncode, out, err

    def sh(self, script, *args, stdin=None):
        rc, out, err = self.run(['/bin/sh', '-c', script, 'sh', *args], stdin)
        if rc:
            raise RuntimeError(f'agent shell step failed ({rc}): {err[-1500:]}')
        return out

    def write(self, name, text):
        self.sh('umask 077 && cat > "$1"', name, stdin=text)

    def edit(self, name, old, new):
        text = self.sh('cat "$1"', name)
        if text.count(old) != 1:
            raise RuntimeError(f'{name}: edit anchor not found exactly once')
        self.write(name, text.replace(old, new))

    def diff(self, base, edited, *extra):
        rc, out, err = self.run([self.env['ZORN'], '--json', 'diff', base, edited, *extra])
        reply = json.loads(out)
        if rc or not reply.get('ok'):
            raise RuntimeError(f'offline diff failed ({rc}): {out[:2000]} {err[:500]}')
        return reply['result']


def proposal_id(params):
    body = dict(params, zorn='proposal/v1', cell=CELL)
    data = json.dumps(body, separators=(',', ':'), sort_keys=True, ensure_ascii=False).encode()
    return hashlib.sha256(data).hexdigest()


def run(g):
    agent = Agent(g)
    store = [Path(g.store, name) for name in ('control/ledger.ndjson', 'cell/journal.ndjson')]
    journals = lambda: [p.read_bytes() for p in store]
    state = lambda: g.agent('state')['result']['value']

    def wait_state(label, predicate):
        deadline = time.monotonic() + 30
        while time.monotonic() < deadline:
            value = state()
            if predicate(value):
                return value
            time.sleep(0.02)
        g.check(label + ' (timed out)', False)

    def saved_source():
        """One managed `source` reply: its text is the diff base and its pair is the patch base."""
        reply = g.agent('source')['result']
        agent.write('base.zorn', reply['text'])
        return reply

    def request(saved, text, nonce=True):
        params = dict(base_commit=saved['commit_id'], base_ir_hash=saved['ir_hash'], source=text)
        if nonce:
            params['nonce'] = secrets.token_hex(16)
        return params

    def unknown(params):
        reply = g.agent('proposal', {'proposal_id': proposal_id(params)}, rc=4)['error']
        return reply['code'] == 'E_BAD_REQUEST' and reply['details']['reason'] == 'unknown_proposal'

    def refused(label, params, code, rc):
        before, held, ledger = g.facts(), state(), journals()
        reply = g.agent('submit', params, rc=rc)
        found = [reply['error']['code']] if rc == 4 else [d['code'] for d in reply['diagnostics']]
        g.check(label + ': refused with ' + code, reply['ok'] is False and found[:1] == [code])
        g.check(label + ': head, grants, state and journals unchanged, no receipt',
                g.facts() == before and state() == held and journals() == ledger and unknown(params))

    head = g.facts()
    g.check('project seed is the bootstrap root without grants',
            g.agent('inspect')['result']['cell'] == CELL and head[1] == SEED_HASH and head[2] == [])
    hosts = [pid for pid, (comm, _) in descendants(g.daemon['pid']).items() if comm == 'zorn-host']
    g.check('work queue runs on the selected native host', len(hosts) == 1
            and Path(f'/proc/{hosts[0]}/exe').samefile(Path(g.bin, 'zorn-host')))

    # The workspace belongs to the agent; the operator's project and seed stay private.
    agent.sh('cp -R "$KIT/work-queue" ws && chmod -R u+w ws && chmod 700 ws')
    ws = Path(g.home, 'ws')
    probe = 'import json,os,sys; print(json.dumps([os.getuid(), *[os.access(p, os.R_OK) for p in sys.argv[1:]]]))'
    rc, seen_by_agent, _ = agent.run(['/usr/bin/python3', '-I', '-c', probe, g.seed,
                                      os.path.join(g.op_dir, 'work-queue/queue.zornproj')])
    reader = g.process('operator', ['/usr/bin/python3', '-I', '-c', probe, str(ws / 'queue.zornproj'), str(ws / 'cell.zorn')])
    g.check('agent workspace is agent-private; operator project and seed are not readable by the agent',
            ws.stat().st_uid == g.demo.agent[0] and ws.stat().st_mode & 0o7777 == 0o700
            and rc == 0 and json.loads(seen_by_agent) == [g.demo.agent[0], False, False]
            and g.result(reader, None, 0) == [g.demo.operator[0], False, False])

    s1 = saved_source()
    g.check('managed source is the packed canonical program with its live pair',
            s1['text'] == ORACLE.read_text() and (s1['commit_id'], s1['ir_hash']) == head[:2])

    # A manifest or a path is not patch text: the service never reads the agent's files.
    for label, text in [('manifest text', (EXAMPLE / 'queue.zornproj').read_text()),
                        ('relative project path', 'ws/queue.zornproj'),
                        ('absolute project path', str(ws / 'queue.zornproj'))]:
        checked = g.agent('verify', request(s1, text, nonce=False), rc=1)
        g.check(label + ' in place of patch text: verify reports a compiler diagnostic',
                checked['ok'] is False and checked['diagnostics'] and g.facts() == head)
        refused(label + ' in place of patch text', request(s1, text), checked['diagnostics'][0]['code'], 1)

    # 1. Ordinary commit derived offline from an edited member.
    agent.edit('ws/cell.zorn', STEP_SEED, STEP_FILL)
    before, ledger, held = g.facts(), journals(), state()
    fill = agent.diff('base.zorn', 'ws/queue.zornproj')
    g.check('offline diff anchors to the saved hash and changes the edited function',
            fill['base_ir_hash'] == s1['ir_hash'] and fill['changed'] == ['work_queue.step']
            and fill['text'].startswith(f'patch {CELL} base #{s1["ir_hash"]} {{\n') and fill['migration'] is None)
    g.check('offline diff carries no grant, receipt or commit and installs nothing',
            not LOCAL_AUTHORITY & fill.keys() and g.facts() == before and journals() == ledger
            and state() == held and held['len'] == 0)
    checked = g.agent('verify', request(s1, fill['text'], nonce=False))['result']
    g.check('verify of the saved pair matches the offline candidate', checked['ir_hash'] == fill['ir_hash']
            and checked['added_caps'] == [] and g.facts() == before and journals() == ledger and state() == held)
    params = request(s1, fill['text'])
    receipt = g.agent('submit', params)['result']
    after = g.facts()
    g.check('ordinary project edit commits with its receipt',
            receipt['status'] == 'committed' and receipt['proposal_id'] == proposal_id(params)
            and after == (receipt['commit_id'], fill['ir_hash'], [], head[3]) and receipt['commit_id'] > s1['commit_id'])
    filled = wait_state('edited step is live', lambda v: v['len'] == 1)
    g.check('edited step changes the observable queue', filled == {'items': [101, 0, 0, 0], 'head': 0, 'len': 1, 'rejected': 0})
    reopened = g.agent('source')['result']
    rc, packed, _ = agent.run([agent.env['ZORN'], 'pack', 'ws/queue.zornproj'])
    g.check('live source is the packed edited workspace', rc == 0 and reopened['text'] == packed
            and (reopened['commit_id'], reopened['ir_hash']) == after[:2])
    g.stop_daemon()
    g.start_daemon(initial=False)
    g.check('reopened head, queue and receipt match the edit', g.facts() == after and state() == filled
            and g.agent('proposal', {'proposal_id': receipt['proposal_id']})['result'] == receipt)

    # 2. A stale pair: the patch from the seed after the head moved on.
    refused('stale (commit_id, ir_hash) after a commit', request(s1, fill['text']), 'E_PATCH_STALE_BASE', 4)

    # 3. A stale pair whose hash is current: an intervening same-hash repair advanced the commit.
    s2 = saved_source()
    agent.edit('ws/queue/operations.zorn', PUSH_OLD, PUSH_NEW)
    positive = agent.diff('base.zorn', 'ws/queue.zornproj')
    agent.write('repair.zorn', f'''patch {CELL} base #{s2["ir_hash"]} {{
    migrate QueueState#{head[3]} -> QueueState (old) {{
        return QueueState {{ rejected: old.rejected + 1u64, ..old }};
    }}
}}
''')
    repair = agent.diff('base.zorn', 'base.zorn', '--migrate', 'repair.zorn')
    g.check('offline repair keeps the program hash and carries a migration',
            repair['ir_hash'] == s2['ir_hash'] and repair['changed'] == [] and repair['migration'] is not None
            and positive['changed'] == ['queue_push'] and positive['base_ir_hash'] == s2['ir_hash'])
    fixed = g.agent('submit', request(s2, repair['text']))['result']
    repaired = g.facts()
    g.check('same-hash repair commits a new head with the same IR hash', fixed['status'] == 'committed'
            and repaired[:3] == (fixed['commit_id'], s2['ir_hash'], []) and fixed['commit_id'] > s2['commit_id']
            and state() == {**filled, 'rejected': 1})
    refused('stale commit_id with the current ir_hash', request(s2, positive['text']), 'E_PATCH_STALE_BASE', 4)
    s3 = saved_source()
    again = agent.diff('base.zorn', 'ws/queue.zornproj')
    params = request(s3, again['text'])
    accepted = g.agent('submit', params)['result']
    g.check('the same edit from one fresh source reply commits', again['text'] == positive['text']
            and (s3['commit_id'], s3['ir_hash']) == repaired[:2] and accepted['status'] == 'committed'
            and g.facts() == (accepted['commit_id'], positive['ir_hash'], [], head[3])
            and state() == {**filled, 'rejected': 1})

    # 4. A declared capability stays pending until the operator approves that exact proposal.
    s4 = saved_source()
    agent.edit('ws/cell.zorn', STEP_FILL, STEP_LOG)
    agent.edit('ws/cell.zorn', '    caps: [];\n', '    caps: [log];\n')
    base, ledger, held = g.facts(), journals(), state()
    logged = agent.diff('base.zorn', 'ws/queue.zornproj')
    g.check('offline diff of a declared capability is only a local ceiling', 'caps: [log];' in logged['text']
            and logged['base_ir_hash'] == s4['ir_hash'] and not LOCAL_AUTHORITY & logged.keys()
            and g.facts() == base and base[2] == [] and journals() == ledger and state() == held)
    checked = g.agent('verify', request(s4, logged['text'], nonce=False))['result']
    g.check('verify reports the capability the edit adds', checked['added_caps'] == ['log']
            and checked['ir_hash'] == logged['ir_hash'] and g.facts() == base and journals() == ledger and state() == held)
    live_log = Path(g.daemon['log'])

    def pending(label):
        params = request(s4, logged['text'])
        ref = {'proposal_id': proposal_id(params)}
        receipt = g.agent('submit', params)['result']
        review = g.operator_call('review', ref)['result']
        g.check(label + ': pending, reviewed exactly, nothing installed',
                receipt == {**ref, 'status': 'pending'} and g.agent('proposal', ref)['result'] == receipt
                and review == dict(cell=CELL, source=logged['text'], base_commit=s4['commit_id'],
                                   base_ir_hash=s4['ir_hash'], candidate_ir_hash=logged['ir_hash'],
                                   added_caps=['log'], decision='pending')
                and g.facts() == base and state() == held)
        return params, ref

    _, denied_ref = pending('capability request to deny')
    error = g.operator_call('deny', denied_ref, rc=4)['error']
    denied = g.agent('proposal', denied_ref)['result']
    g.check('denied capability request: terminal receipt, no grant, head and state unchanged',
            error['code'] == 'E_CAP_NOT_GRANTED' and denied['status'] == 'denied'
            and g.operator_call('approve', denied_ref, rc=4)['error']['code'] == 'E_CAP_NOT_GRANTED'
            and g.facts() == base and state() == held)
    approved_params, approved_ref = pending('capability request to approve')
    other = {'proposal_id': proposal_id(dict(approved_params, nonce=secrets.token_hex(16)))}
    g.check('approval of a different proposal ID is refused',
            g.operator_call('approve', other, rc=4)['error']['details']['reason'] == 'unknown_proposal'
            and g.facts() == base and state() == held)
    g.check('unapproved log capability emits no job record', b'202' not in live_log.read_bytes().splitlines())
    approved = g.operator_call('approve', approved_ref)['result']
    final = g.facts()
    g.check('approved exact proposal commits the capability and the edit',
            approved['status'] == 'committed' and final == (approved['commit_id'], logged['ir_hash'], ['log'], head[3])
            and g.agent('proposal', approved_ref)['result'] == approved)
    grown = wait_state('approved step is live', lambda v: v['len'] == 2)
    g.check('approved capability emits the queued job to the operator log',
            b'202' in live_log.read_bytes().splitlines())
    g.check('approved step queues behind the earlier job', grown == {'items': [101, 202, 0, 0], 'head': 0, 'len': 2, 'rejected': 1})
    g.stop_daemon()
    g.start_daemon(initial=False)
    g.check('reopened head, grant, queue and both decisions are durable', g.facts() == final and state() == grown
            and g.agent('proposal', denied_ref)['result'] == denied
            and g.agent('proposal', approved_ref)['result'] == approved)
    g.check('the service never needed the agent workspace',
            all(str(ws) not in p.read_text(errors='replace') for p in Path(g.store).rglob('*') if p.is_file()))
