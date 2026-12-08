"""Prepared exact-base handoff under the two real UIDs (DESIGN.md §10.4).

The operator bootstraps the frozen v0.3 work queue. The agent keeps its project in a workspace
only it can read and runs the published runbook blocks of `examples/work-queue/README.md`
(`prepared-*`) verbatim, as its own UID, with only `zorn` from its kit on `PATH`. Each block
saves one managed `source` reply and pristine project, prepares and verifies the edit, adds a
nonce to those exact params for submission, or looks up its receipt without dispatching.

Checks: the prepared objects against their expected keys, the saved pair and the ordinary
offline `diff`; the live program hash, the actual FIFO state and the independently read journal
commit; a stale pristine copy refused locally, without the agent stream; old params refused
after the head returned to the same hash; a capability pending until the operator approves that
exact proposal; a lost submit reply reconciled with the retained params across a daemon kill to
a single durable commit. The v0.3 (`projects`) and v0.4 (`array_extents`) manual-client
scenarios stay independent controls.
"""
import json
import os
from pathlib import Path
import re
import secrets
import shutil
import signal
import subprocess
import time

from array_extents import published_commit_id
from launcher import descendants
from projects import Agent, CELL, EXAMPLE, ORACLE, SEED_HASH, STEP_SEED, copy_project, proposal_id
from recovery import rows, wait_for

RUNBOOK = EXAMPLE / 'README.md'
KIT_DIR = 'work-queue-prepared'
WS = 'ws-prepared'  # earlier scenarios leave their own workspaces in the shared agent home
NAME = 'prepared: '
VERIFY_KEYS = {'base_commit', 'base_ir_hash', 'source'}
SUBMIT_KEYS = VERIFY_KEYS | {'nonce'}

# FIFO change: on the empty queue the step queues 11, 22 and 33 once and dequeues the oldest.
STEP_FIFO = '''fn work_queue.step(inout s: QueueState, _dt: f64) -> void {
    if s.len == 0usize && s.rejected == 0u64 {
        let _a: bool = queue_push(inout s, 11);
        let _b: bool = queue_push(inout s, 22);
        let _c: bool = queue_push(inout s, 33);
        let _d: Option<i64> = queue_pop(inout s);
    }
}
'''
FIFO = {'items': [0, 22, 33, 0], 'head': 1, 'len': 2, 'rejected': 0}
# Declared capability: queue job 404 behind the others while fewer than three wait, and log it.
# The new extern goes at the end of the last member, where the merge places an added
# declaration, so the committed program is the edited project (`diff` reports `reordered: false`).
EXTERN_LOG = '\nextern "C" fn zorn_log_i64(v: i64) caps [log] -> void;\n'
STEP_LOG = '''fn work_queue.step(inout s: QueueState, _dt: f64) caps [log] -> void {
    if s.len < 3usize {
        if queue_push(inout s, 404) {
            zorn_log_i64(404);
        }
    }
}
'''
LOGGED = {'items': [0, 22, 33, 404], 'head': 1, 'len': 3, 'rejected': 0}
# The change whose reply is lost: dequeue the oldest job once while three wait.
STEP_POP = '''fn work_queue.step(inout s: QueueState, _dt: f64) -> void {
    if s.len == 3usize {
        let _d: Option<i64> = queue_pop(inout s);
    }
}
'''
POPPED = {'items': [0, 0, 33, 404], 'head': 2, 'len': 2, 'rejected': 0}


def block(name):
    """The published runbook block, exactly as a reader copies it."""
    found = re.search(r'^<!-- guide: ' + re.escape(name) + r' -->\n```sh\n(.*?)^```$', RUNBOOK.read_text(),
                      re.M | re.S)
    if not found:
        raise RuntimeError(f'{RUNBOOK.name}: missing {name} block')
    return found.group(1)


def fifo(value):
    cap = len(value['items'])
    return [value['items'][(value['head'] + i) % cap] for i in range(value['len'])]


def prepare(g):
    """The operator selects the frozen v0.3 seed; the agent's kit gets a read-only project copy."""
    demo = g.demo
    seed = Path(demo.op_dir, 'work_queue_prepared.zorn')
    shutil.copyfile(ORACLE, seed)
    os.chown(seed, *demo.operator)
    os.chmod(seed, 0o400)
    copy_project(Path(demo.kit, KIT_DIR), *demo.operator, 0o755, 0o444)
    demo.cell, demo.seed = CELL, str(seed)


def run(g):
    agent = Agent(g)
    store = [Path(g.store, name) for name in ('control/ledger.ndjson', 'cell/journal.ndjson')]
    journals = lambda: [p.read_bytes() for p in store]
    state = lambda: g.agent('state')['result']['value']
    ws = Path(g.home, WS)

    def check(label, condition):
        g.check(NAME + label, condition)

    def snapshot():
        return g.facts(), state(), journals()

    def wait_state(label, predicate):
        deadline = time.monotonic() + 30
        while time.monotonic() < deadline:
            value = state()
            if predicate(value):
                return value
            time.sleep(0.02)
        check(label + ' (timed out)', False)

    def delegated(script, label, env=None, rc=0):
        """A shell step of the agent with its delegated stream, its home and its kit's CLI."""
        proc = g.spawn('agent', ['/bin/sh', '-c', script], pass_fd=g.daemon['agent_end'].fileno(),
                       env=dict(g.agent_env(), PATH=g.kit + ':/usr/bin:/bin', AGENT_PROJECT=str(ws), **(env or {})),
                       cwd=g.home, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
        out, err = g.communicate(proc, timeout=120)
        if proc.returncode != rc:
            raise RuntimeError(f'{label}: expected exit {rc}, got {proc.returncode}: {out[-1500:]} {err[-1500:]}')
        return out

    def guide(name, work=None, rc=0, **env):
        """Runs one published runbook block verbatim as the agent.

        A reader runs the blocks in one shell; later blocks inherit `set -eu`, `umask 077` and
        `$work` from `prepared-save`.
        """
        script = (block(name) + 'printf "%s" "$work"\n' if name == 'prepared-save'
                  else 'set -eu\numask 077\n' + block(name))
        if work is not None:
            env['work'] = work
        return delegated(script, 'runbook block ' + name, env, rc)

    def read(path):
        return agent.sh('cat "$1"', path)

    def load(path):
        return json.loads(read(path))

    def keep(src, dest):
        agent.sh('cp "$1" "$2"', src, dest)

    def unknown(params):
        reply = g.agent('proposal', {'proposal_id': proposal_id(params)}, rc=4)['error']
        return reply['code'] == 'E_BAD_REQUEST' and reply['details']['reason'] == 'unknown_proposal'

    def offline_prepare(work, before, edited, *extra, json_mode=False):
        """`zorn prepare` without the delegated stream: it cannot reach the service."""
        argv = [agent.env['ZORN'], *(['--json'] if json_mode else []), 'prepare', work + '/reply.json', before, edited, *extra]
        return agent.run(argv)

    def commit_row(ref):
        found = [r for r in rows(store[1]) if r['type'] == 'commit' and r['note'] == 'managed:' + ref]
        return found

    def save(label):
        work = guide('prepared-save')
        reply = load(work + '/reply.json')
        facts = g.facts()
        check(label + ': saved reply is the live pair and the pristine copy is read-only',
              reply['ok'] is True and reply['command'] == 'managed' and reply['diagnostics'] == []
              and (reply['result']['commit_id'], reply['result']['ir_hash']) == facts[:2]
              and Path(work).parent == Path(g.home) and Path(work).stat().st_mode & 0o077 == 0
              and Path(work, 'pristine/queue.zornproj').stat().st_mode & 0o222 == 0)
        return work, reply['result']

    # --- the frozen v0.3 program runs under the operator's seed ----------------------------------
    head = g.facts()
    ids = [g.result(g.process(role, ['/usr/bin/python3', '-I', '-c', 'import os; print(os.getuid())']), None, 0)
           for role in ('operator', 'agent')]
    check(f'operator uid {ids[0]} and agent uid {ids[1]} are distinct and unprivileged',
          ids == [g.demo.operator[0], g.demo.agent[0]] and ids[0] != ids[1] and 0 not in ids)
    hosts = [pid for pid, (comm, _) in descendants(g.daemon['pid']).items() if comm == 'zorn-host']
    check(f'work queue runs on the selected host {g.demo.args.host}', len(hosts) == 1
          and Path(f'/proc/{hosts[0]}/exe').samefile(Path(g.bin, 'zorn-host'))
          and Path(g.bin, 'zorn-host').read_bytes() == Path(g.demo.args.host).read_bytes())
    check('frozen v0.3 seed is the bootstrap root without grants',
          g.agent('inspect')['result']['cell'] == CELL and head[1] == SEED_HASH and head[2] == []
          and state() == {'items': [0, 0, 0, 0], 'head': 0, 'len': 0, 'rejected': 0})

    agent.sh('cp -R "$KIT/$1" "$2" && chmod -R u+w "$2" && chmod 700 "$2"', KIT_DIR, WS)
    probe = 'import json,os,sys; print(json.dumps([os.access(p, os.R_OK) for p in sys.argv[1:]]))'
    rc, seen, _ = agent.run(['/usr/bin/python3', '-I', '-c', probe, g.seed])
    reader = g.process('operator', ['/usr/bin/python3', '-I', '-c', probe, str(ws / 'queue.zornproj'), str(ws / 'cell.zorn')])
    check('agent workspace is agent-private; the operator seed is not readable by the agent',
          ws.stat().st_uid == g.demo.agent[0] and ws.stat().st_mode & 0o7777 == 0o700
          and rc == 0 and json.loads(seen) == [False] and g.result(reader, None, 0) == [False, False])

    # --- 1. a FIFO change through the published save / verify / submit blocks ------------------
    w1, r1 = save('first edit')
    check('first edit: saved source is the frozen v0.3 program', r1['text'] == ORACLE.read_text())
    agent.edit(WS + '/cell.zorn', STEP_SEED, STEP_FIFO)
    before = snapshot()
    shown = guide('prepared-verify', w1)
    params = load(w1 + '/verify.json')
    verified = load(w1 + '/verified.json')
    agent.write('base.zorn', r1['text'])
    ordinary = agent.diff('base.zorn', WS + '/queue.zornproj')
    check('verify params: exactly base_commit, base_ir_hash and source, copied from the saved reply',
          set(params) == VERIFY_KEYS and type(params['base_commit']) is int
          and params['base_commit'] == r1['commit_id'] and params['base_ir_hash'] == r1['ir_hash'] == SEED_HASH)
    check('verify params carry the ordinary offline patch, no path, receipt or approval',
          params['source'] == ordinary['text'] and ordinary['changed'] == ['work_queue.step']
          and ordinary['migration'] is None and ordinary['reordered'] is False and str(ws) not in params['source'] and w1 not in params['source']
          and 'nonce' not in params)
    check('verify of the prepared params matches the offline candidate and adds no capability',
          shown == read(w1 + '/verified.json') and verified['ok'] is True
          and verified['result']['ir_hash'] == ordinary['ir_hash'] and verified['result']['added_caps'] == [])
    check('verify alone leaves head, grants, state and journals unchanged', snapshot() == before)

    # `--json` wraps the same object once; identical inputs give identical bytes.
    rc_a, text_a, _ = offline_prepare(w1, w1 + '/pristine/queue.zornproj', WS + '/queue.zornproj')
    rc_b, text_b, _ = offline_prepare(w1, w1 + '/pristine/queue.zornproj', WS + '/queue.zornproj')
    rc_j, wrapped, _ = offline_prepare(w1, w1 + '/pristine/queue.zornproj', WS + '/queue.zornproj', json_mode=True)
    envelope = json.loads(wrapped)
    check('offline prepare is byte-repeatable and --json wraps the same params once',
          rc_a == rc_b == rc_j == 0 and text_a == text_b == read(w1 + '/verify.json')
          and envelope['ok'] is True and envelope['command'] == 'prepare' and envelope['result'] == params)

    agent.edit(WS + '/cell.zorn', STEP_FIFO, STEP_POP)  # A later edit is not the verified patch.
    guide('prepared-submit', w1)
    agent.edit(WS + '/cell.zorn', STEP_POP, STEP_FIFO)
    submit = load(w1 + '/submit.json')
    receipt = load(w1 + '/receipt.json')['result']
    after = g.facts()
    ref = proposal_id(submit)
    check('workspace changed after verification: submitted params still match the reviewed patch',
          set(submit) == SUBMIT_KEYS and {k: submit[k] for k in VERIFY_KEYS} == params
          and re.fullmatch('[0-9a-f]{32}', submit['nonce']) is not None)
    found = commit_row(ref)
    check('prepared FIFO change commits once; receipt matches the journal commit and its parent',
          receipt == {'proposal_id': ref, 'status': 'committed', 'commit_id': after[0],
                      'generation': receipt['generation']}
          and len(found) == 1 and found[0]['seq'] == after[0] and found[0]['gen'] == receipt['generation']
          and found[0]['parent'] == r1['commit_id'] and found[0]['ir_hash'] == ordinary['ir_hash']
          and after == (receipt['commit_id'], ordinary['ir_hash'], [], head[3]))
    guide('prepared-submit', w1, rc=1)
    check('a repeated submit block keeps the original nonce and receipt',
          load(w1 + '/submit.json') == submit and load(w1 + '/receipt.json')['result'] == receipt
          and g.facts() == after and len(commit_row(ref)) == 1)
    live = g.agent('source')['result']
    rc, packed, _ = agent.run([agent.env['ZORN'], 'pack', WS + '/queue.zornproj'])
    check('live program hash and source are the edited project',
          rc == 0 and live['text'] == packed and (live['commit_id'], live['ir_hash']) == after[:2])
    filled = wait_state('prepared FIFO step is live', lambda v: v['len'] == 2)
    check('actual FIFO state: 11 dequeued, 22 then 33 waiting', filled == FIFO and fifo(filled) == [22, 33])
    review = g.operator_call('review', {'proposal_id': ref})['result']
    check('operator review shows the exact prepared source and base',
          review['source'] == submit['source'] and review['base_commit'] == submit['base_commit']
          and review['base_ir_hash'] == submit['base_ir_hash'] and review['added_caps'] == [])

    # --- 2. a stale pristine copy is refused locally, without sending --------------------------
    keep(w1 + '/verify.json', 'old-verify.json')
    keep(w1 + '/reply.json', 'old-reply.json')
    # A fresh reply after the commit, with the pristine copy of the seed still in place.
    delegated('printf "%s\\n" "{}" | zorn --json managed --fd "$AGENT_FD" source > "$work/reply.json"',
              'fresh source reply', {'work': w1})
    before = snapshot()
    rc, out, err = offline_prepare(w1, w1 + '/pristine/queue.zornproj', WS + '/queue.zornproj')
    rc_j, wrapped, _ = offline_prepare(w1, w1 + '/pristine/queue.zornproj', WS + '/queue.zornproj', json_mode=True)
    error = json.loads(wrapped)['error']
    check('stale pristine copy: prepare exits 1 with E_PATCH_STALE_BASE and prints no params',
          rc == rc_j == 1 and out == '' and error['code'] == 'E_PATCH_STALE_BASE'
          and error['details']['expected'] == after[1] and error['details']['actual'] == SEED_HASH)
    guide('prepared-verify', w1, rc=1)
    check('stale pristine copy through the verify block: nothing sent, no params, nothing changed',
          read(w1 + '/verify.json') == '' and snapshot() == before)

    # Reconciled: the live program is the agent's committed project; save again, revert the step.
    w2, r2 = save('reconciled edit')
    check('reconciled edit: saved pair is the committed head', (r2['commit_id'], r2['ir_hash']) == after[:2])
    agent.edit(WS + '/cell.zorn', STEP_FIFO, STEP_SEED)
    guide('prepared-verify', w2)
    guide('prepared-submit', w2)
    back = load(w2 + '/receipt.json')['result']
    returned = g.facts()
    check('reverting the step returns the live program to the seed hash at a later commit',
          back['status'] == 'committed' and returned == (back['commit_id'], SEED_HASH, [], head[3])
          and returned[0] > after[0] > r1['commit_id'] and state() == FIFO)

    # --- 3. the head returned to the same hash: old prepared params are still stale ------------
    before = snapshot()
    old_verify = load('old-verify.json')
    error = g.agent('verify', old_verify, rc=4)['error']
    check('old verify params at the same hash: E_PATCH_STALE_BASE',
          error['code'] == 'E_PATCH_STALE_BASE' and old_verify['base_ir_hash'] == returned[1]
          and old_verify['base_commit'] < returned[0] and snapshot() == before)
    # Local preparation still succeeds for the old commit; only the service refuses it.
    agent.sh('cp "$1" "$2/reply.json"', 'old-reply.json', w1)
    nonce = secrets.token_hex(16)
    rc, out, _ = offline_prepare(w1, w1 + '/pristine/queue.zornproj', w2 + '/pristine/queue.zornproj', '--nonce', nonce)
    old_submit = json.loads(out)
    reply = g.agent('submit', old_submit, rc=4)
    check('old commit prepared again locally; submit refuses it with E_PATCH_STALE_BASE, no receipt',
          rc == 0 and old_submit == dict(params, nonce=nonce) and reply['error']['code'] == 'E_PATCH_STALE_BASE'
          and snapshot() == before and unknown(old_submit))

    # --- 4. a declared capability stays pending until the operator approves that exact proposal --
    w3, r3 = save('capability edit')
    agent.edit(WS + '/cell.zorn', STEP_SEED, STEP_LOG)
    agent.edit(WS + '/cell.zorn', '    caps: [];\n', '    caps: [log];\n')
    agent.write(WS + '/cell.zorn', read(WS + '/cell.zorn') + EXTERN_LOG)
    merged = agent.diff(w3 + '/pristine/queue.zornproj', WS + '/queue.zornproj')
    check('capability edit adds the extern where the merge places it',
          merged['reordered'] is False and merged['added'] == ['zorn_log_i64'])
    base = snapshot()
    guide('prepared-verify', w3)
    checked = load(w3 + '/verified.json')['result']
    check('verify reports the capability the prepared edit adds',
          checked['added_caps'] == ['log'] and snapshot() == base)
    guide('prepared-submit', w3)
    asked = load(w3 + '/submit.json')
    ref = {'proposal_id': proposal_id(asked)}
    pending = load(w3 + '/receipt.json')['result']
    review = g.operator_call('review', ref)['result']
    check('capability request: pending, reviewed exactly, nothing installed',
          pending == {**ref, 'status': 'pending'} and review['source'] == asked['source']
          and (review['base_commit'], review['base_ir_hash']) == (r3['commit_id'], r3['ir_hash'])
          and review['added_caps'] == ['log'] and review['decision'] == 'pending' and g.facts() == base[0]
          and state() == base[1])
    guide('prepared-reconcile', w3, proposal_id=ref['proposal_id'])
    check('pending receipt lookup and an identical resubmission both keep the original proposal',
          load(w3 + '/status.json')['result'] == pending and g.agent('submit', asked)['result'] == pending
          and g.facts() == base[0])
    other = {'proposal_id': proposal_id(dict(asked, nonce=secrets.token_hex(16)))}
    check('approval of a different proposal ID is refused and installs nothing',
          g.operator_call('approve', other, rc=4)['error']['details']['reason'] == 'unknown_proposal'
          and g.facts() == base[0] and state() == base[1])
    approved = g.operator_call('approve', ref)['result']
    granted = g.facts()
    check('approved exact proposal commits the edit and the capability',
          approved['status'] == 'committed' and granted == (approved['commit_id'], checked['ir_hash'], ['log'], head[3])
          and g.agent('proposal', ref)['result'] == approved)
    live = g.agent('source')['result']
    rc, packed, _ = agent.run([agent.env['ZORN'], 'pack', WS + '/queue.zornproj'])
    check('the committed program is the edited project, so it can be frozen again',
          rc == 0 and live['text'] == packed and live['ir_hash'] == merged['ir_hash'] == checked['ir_hash'])
    logged = wait_state('approved step is live', lambda v: v['len'] == 3)
    check('actual FIFO state: 404 queued behind 22 and 33 and logged',
          logged == LOGGED and fifo(logged) == [22, 33, 404]
          and b'404' in Path(g.daemon['log']).read_bytes().splitlines())
    approved_ref = ref

    # --- 5. the submit reply is lost; the retained params reconcile across a daemon kill --------
    w4, r4 = save('lost-reply edit')
    agent.edit(WS + '/cell.zorn', STEP_LOG, STEP_POP)
    agent.edit(WS + '/cell.zorn', EXTERN_LOG, '')
    guide('prepared-verify', w4)
    dequeue = load(w4 + '/verified.json')['result']
    check('verify of the dequeue adds no capability', dequeue['added_caps'] == [])
    nonce = secrets.token_hex(16)
    rc, out, _ = offline_prepare(w4, w4 + '/pristine/queue.zornproj', WS + '/queue.zornproj', '--nonce', nonce)
    agent.write(w4 + '/submit.json', out)
    lost = json.loads(out)
    ref = {'proposal_id': proposal_id(lost)}
    before = g.facts()
    frame = json.dumps({'v': 2, 'id': 'lost', 'method': 'submit', 'params': lost}) + '\n'
    g.demo.run('agent', ['/usr/bin/python3', '-I', '-c',
               "import os, socket, sys; s = socket.socket(fileno=int(os.environ['AGENT_FD'])); "
               "s.shutdown(socket.SHUT_RD); s.sendall(sys.argv[1].encode()); s.shutdown(socket.SHUT_WR)", frame],
               pass_fd=g.daemon['agent_end'].fileno(), env=g.agent_env(), cwd=g.home)
    published = wait_for(g, NAME + 'submission with the lost reply publishes its host commit',
                         lambda: published_commit_id(store[1].with_name('HEAD'), before[0]))
    g.stop_daemon(signal.SIGKILL)
    g.start_daemon(initial=False)
    deadline = time.monotonic() + 30
    while g.agent('inspect')['result']['status'] != 'ready':
        if time.monotonic() >= deadline:
            check('recovered service is ready (timed out)', False)
        time.sleep(0.02)
    guide('prepared-reconcile', w4, proposal_id=ref['proposal_id'])
    settled = load(w4 + '/status.json')['result']
    found = commit_row(ref['proposal_id'])
    rc, again, _ = offline_prepare(w4, w4 + '/pristine/queue.zornproj', WS + '/queue.zornproj', '--nonce', nonce)
    check('the same inputs and nonce reproduce the retained submit params byte for byte',
          rc == 0 and again == read(w4 + '/submit.json'))
    check('retained params reconcile to a single durable commit after the daemon kill',
          len(found) == 1 and found[0]['seq'] == published and found[0]['parent'] == before[0]
          and settled == {**ref, 'status': 'committed', 'commit_id': found[0]['seq'], 'generation': found[0]['gen']}
          and g.agent('proposal', ref)['result'] == settled)
    popped_facts = g.facts()
    check('reconciled head keeps the grant and runs the dequeue',
          popped_facts == (settled['commit_id'], dequeue['ir_hash'], ['log'], head[3])
          and found[0]['ir_hash'] == dequeue['ir_hash'])
    popped = wait_state('dequeue step is live', lambda v: v['len'] == 2)
    check('actual FIFO state: 22 dequeued, 33 then 404 waiting', popped == POPPED and fifo(popped) == [33, 404])
    check('resending the retained params again commits nothing more',
          g.agent('submit', lost)['result'] == settled and len(commit_row(ref['proposal_id'])) == 1
          and g.facts() == popped_facts)

    # --- durable reopen ---------------------------------------------------------------------------
    g.stop_daemon()
    g.start_daemon(initial=False)
    check('reopened head, grant, queue and receipts are durable',
          g.facts() == popped_facts and state() == POPPED
          and g.agent('proposal', ref)['result'] == settled
          and g.agent('proposal', approved_ref)['result'] == approved)
    paths = [str(ws), w1, w2, w3, w4]
    check('the service never received a workspace path',
          all(not any(p in f.read_text(errors='replace') for p in paths)
              for f in Path(g.store).rglob('*') if f.is_file()))
