"""A source-only fixed-array resize under the two real UIDs (DESIGN.md §§8.5.1, 10.3).

The operator bootstraps the frozen v0.3 work queue (`tests/projects/work_queue/expected.zorn`,
which spells the capacity five times). The agent keeps its own copy of the single-extent
project (`examples/work-queue/with-extents`) in a workspace only it can read. Every change starts
from one saved managed `source` reply, goes through offline `zorn diff` and sends only the
patch text with the saved `(commit_id, ir_hash)` pair:

1. adopt the four-slot v0.4 spelling at the same layout (no migration, same state type hash);
2. wrap a nonempty queue of distinct jobs with the live queue operations, then restore the
   project's step, so the live program is the four-slot project again;
3. resize 4 -> 8 by editing exactly the declaration `items: [i64; 4]` and supplying the
   project's `migrate_capacity.zorn`, after a stale pair and a trapping migration are refused.

Expected states, FIFO orders and identities come from the independent resize oracle
(`tests/projects/work_queue/extents/expectations.json`), never from a run. The operator-only
capability approval is proven by `projects`; this change requests no capability.
"""
import json
import os
from pathlib import Path
import secrets
import signal
import shutil
import time

from launcher import descendants
from projects import Agent, CELL, LOCAL_AUTHORITY, SEED_HASH, proposal_id
from recovery import rows, wait_for

ROOT = Path(__file__).resolve().parents[3]
PROJECT = ROOT / 'examples/work-queue/with-extents'
FROZEN = ROOT / 'tests/projects/work_queue/expected.zorn'
EXTENTS = ROOT / 'tests/projects/work_queue/extents'
EXPECT = json.loads((EXTENTS / 'expectations.json').read_text())
FOUR, EIGHT, EDIT = EXPECT['four'], EXPECT['eight'], EXPECT['capacity_edit']
MIGRATION = Path(EXPECT['migration']).name
KIT_DIR = 'work-queue-extents'
WS = 'ws-extents'  # projects leaves its own `ws` in the shared agent home
NAME = 'array extents: '

STEP_SEED = 'fn work_queue.step(inout _s: QueueState, _dt: f64) -> void {}\n'
# Wrapping the four-slot ring needs the live queue operations, which no managed method calls.
# The step replays the oracle's "fill, refuse and wrap" calls once, on the empty queue only.
CALLS = {'enqueue': 'let _q{n}: bool = queue_push(inout s, {arg});',
         'dequeue': 'let _d{n}: Option<i64> = queue_pop(inout s);'}
# The migration an author writes when forgetting the modulus: it reads past the old ring as
# soon as the queue has wrapped and traps; the old generation and state stay live.
TRAPPING = '''patch work_queue base #{ir} {{
    migrate QueueState#{layout} -> QueueState (old) {{
        let mut next: QueueState = QueueState {{ items: [0; _], head: 0usize, ..old }};
        for i in 0usize..old.len {{
            next.items[i] = old.items[old.head + i];
        }}
        return next;
    }}
}}
'''


def oracle_steps(name):
    part = next(p for p in EXPECT['resize'] if p['name'] == name)
    return part['steps']


def oracle_state(name):
    """The last full expected state of an oracle part, with its independent order and free count."""
    return [s for s in oracle_steps(name) if 'state' in s][-1]


def wrap_step():
    body = [CALLS[s['call']].format(n=n, arg=(s['args'] or [''])[0])
            for n, s in enumerate(oracle_steps('four slots fill, refuse and wrap')) if s.get('call') in CALLS]
    return ('fn work_queue.step(inout s: QueueState, _dt: f64) -> void {\n'
            '    if s.len == 0usize && s.rejected == 0u64 {\n'
            + ''.join(f'        {line}\n' for line in body) + '    }\n}\n')


def logical(value):
    cap = len(value['items'])
    return [value['items'][(value['head'] + i) % cap] for i in range(value['len'])], cap - value['len']


def matches_reflected_items(items, expected):
    cap = len(expected)
    return (items['type'] == f'[i64; {cap}]' and items['total'] == cap
            and json.dumps(items['value']) == json.dumps(expected))


def published_commit_id(head, base_commit):
    # The host publishes HEAD only after syncing the commit's journal record.
    commit_id = int(head.read_text())
    return commit_id if commit_id > base_commit else None


def prepare(g):
    """The operator selects the frozen v0.3 seed; the agent's kit gets a read-only project copy."""
    demo = g.demo
    seed = Path(demo.op_dir, 'work_queue_v03.zorn')
    shutil.copyfile(FROZEN, seed)
    os.chown(seed, *demo.operator)
    os.chmod(seed, 0o400)
    kit = Path(demo.kit, KIT_DIR)
    for name in ['queue.zornproj', *json.loads((PROJECT / 'queue.zornproj').read_text())['sources'], MIGRATION]:
        target = kit / name
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(PROJECT / name, target)
    for root, dirs, files in os.walk(kit):
        for name in dirs + files:
            path = os.path.join(root, name)
            os.chown(path, *demo.operator)
            os.chmod(path, 0o755 if name in dirs else 0o444)
    os.chown(kit, *demo.operator)
    os.chmod(kit, 0o755)
    demo.cell, demo.seed = CELL, str(seed)


def run(g):
    agent = Agent(g)
    store = [Path(g.store, name) for name in ('control/ledger.ndjson', 'cell/journal.ndjson')]
    journals = lambda: [p.read_bytes() for p in store]
    state = lambda: g.agent('state')['result']['value']

    def check(label, condition):
        g.check(NAME + label, condition)

    def wait_state(label, predicate):
        deadline = time.monotonic() + 30
        while time.monotonic() < deadline:
            value = state()
            if predicate(value):
                return value
            time.sleep(0.02)
        check(label + ' (timed out)', False)

    def saved_source(name):
        """One managed `source` reply: its text is the diff base and its pair is the patch base."""
        reply = g.agent('source')['result']
        agent.write(name, reply['text'])
        return reply

    def request(saved, text, nonce=True):
        params = dict(base_commit=saved['commit_id'], base_ir_hash=saved['ir_hash'], source=text)
        if nonce:
            params['nonce'] = secrets.token_hex(16)
        return params

    def unknown(params):
        reply = g.agent('proposal', {'proposal_id': proposal_id(params)}, rc=4)['error']
        return reply['code'] == 'E_BAD_REQUEST' and reply['details']['reason'] == 'unknown_proposal'

    def observed(label, expected, facts):
        """Live state, logical order, free slots and reflected extent against the oracle."""
        root = g.agent('state')['result']
        value = root['value']
        items = g.agent('state', {'path': 'items'})['result']
        cap = len(expected['state']['items'])
        check(label + f': state, FIFO order {expected["order"]}, {expected["free"]} free of {cap} slots',
              json.dumps(value, sort_keys=True) == json.dumps(expected['state'], sort_keys=True)
              and logical(value) == (expected['order'], expected['free'])
              and g.facts() == facts)
        check(label + f': reflected [i64; {cap}] values under the live state type',
              matches_reflected_items(items, expected['state']['items']) and root['type_hash'] == facts[3])

    def commit(label, saved, text, ir_hash, layout):
        params = request(saved, text)
        receipt = g.agent('submit', params)['result']
        after = g.facts()
        check(label + ': committed directly with its receipt, no grant',
              receipt['status'] == 'committed' and receipt['proposal_id'] == proposal_id(params)
              and after == (receipt['commit_id'], ir_hash, [], layout) and receipt['commit_id'] > saved['commit_id'])
        return receipt, after

    # --- the frozen v0.3 program runs under the operator's seed -------------------------------
    head = g.facts()
    ids = [g.result(g.process(role, ['/usr/bin/python3', '-I', '-c', 'import os; print(os.getuid())']), None, 0)
           for role in ('operator', 'agent')]
    check(f'operator uid {ids[0]} and agent uid {ids[1]} are distinct and unprivileged',
          ids == [g.demo.operator[0], g.demo.agent[0]] and ids[0] != ids[1] and 0 not in ids)
    hosts = [pid for pid, (comm, _) in descendants(g.daemon['pid']).items() if comm == 'zorn-host']
    check(f'work queue runs on the selected host {g.demo.args.host}', len(hosts) == 1
          and Path(f'/proc/{hosts[0]}/exe').samefile(Path(g.bin, 'zorn-host'))
          and Path(g.bin, 'zorn-host').read_bytes() == Path(g.demo.args.host).read_bytes())
    check('frozen v0.3 seed is the bootstrap root at the four-slot layout without grants',
          g.agent('inspect')['result']['cell'] == CELL and head[1] == SEED_HASH and head[2] == []
          and head[3] == FOUR['state_type_hash'] and state() == oracle_steps('four slots fill, refuse and wrap')[1]['state'])

    agent.sh('cp -R "$KIT/$1" "$2" && chmod -R u+w "$2" && chmod 700 "$2"', KIT_DIR, WS)
    ws = Path(g.home, WS)
    probe = 'import json,os,sys; print(json.dumps([os.access(p, os.R_OK) for p in sys.argv[1:]]))'
    rc, seen, _ = agent.run(['/usr/bin/python3', '-I', '-c', probe, g.seed])
    reader = g.process('operator', ['/usr/bin/python3', '-I', '-c', probe, str(ws / 'queue.zornproj'), str(ws / MIGRATION)])
    check('agent workspace is agent-private; the operator seed is not readable by the agent',
          ws.stat().st_uid == g.demo.agent[0] and ws.stat().st_mode & 0o7777 == 0o700
          and rc == 0 and json.loads(seen) == [False] and g.result(reader, None, 0) == [False, False])

    # --- 1. same-layout adoption of the v0.4 spelling ------------------------------------------
    s0 = saved_source('frozen.zorn')
    check('managed source is the frozen v0.3 program with its live pair',
          s0['text'] == FROZEN.read_text() and (s0['commit_id'], s0['ir_hash']) == head[:2])
    for label, text in [('project manifest', (PROJECT / 'queue.zornproj').read_text()),
                        ('workspace project path', str(ws / 'queue.zornproj')),
                        ('relative migration path', WS + '/' + MIGRATION)]:
        before, ledger = g.facts(), journals()
        checked = g.agent('verify', request(s0, text, nonce=False), rc=1)
        params = request(s0, text)
        reply = g.agent('submit', params, rc=1)
        check(label + ' in place of patch text: compiler diagnostic, no read, receipt or change',
              checked['ok'] is False and reply['ok'] is False and checked['diagnostics']
              and [d['code'] for d in reply['diagnostics']][:1] == [checked['diagnostics'][0]['code']]
              and g.facts() == before and journals() == ledger and unknown(params))
    adopt = agent.diff('frozen.zorn', WS + '/queue.zornproj')
    check('offline diff adopts the four-slot spelling at the oracle hash without a migration',
          adopt['base_ir_hash'] == SEED_HASH and adopt['ir_hash'] == FOUR['ir_hash'] and adopt['migration'] is None
          and adopt['reordered'] is False and not LOCAL_AUTHORITY & adopt.keys())
    verified = g.agent('verify', request(s0, adopt['text'], nonce=False))['result']
    check('verify of the adoption matches the offline candidate and adds no capability',
          verified['ir_hash'] == FOUR['ir_hash'] and verified['added_caps'] == [] and g.facts() == head)
    _, adopted = commit('same-layout adoption', s0, adopt['text'], FOUR['ir_hash'], head[3])
    s1 = saved_source('adopted.zorn')
    rc, packed, _ = agent.run([agent.env['ZORN'], 'pack', WS + '/queue.zornproj'])
    four_text = (EXTENTS / FOUR['program']).read_text()
    check('live source is the packed four-slot project and keeps `.len` and `[0; _]`',
          rc == 0 and s1['text'] == packed == four_text and (s1['commit_id'], s1['ir_hash']) == adopted[:2]
          and 'state.items.len' in s1['text'] and 'items: [0; _]' in s1['text'])
    check('adoption keeps the state type hash and the empty state', adopted[3] == FOUR['state_type_hash']
          and state() == oracle_steps('four slots fill, refuse and wrap')[1]['state'])

    # --- 2. a nonempty wrapped queue of distinct jobs, then the project's own step again -------
    agent.edit(WS + '/cell.zorn', STEP_SEED, wrap_step())
    fill = agent.diff('adopted.zorn', WS + '/queue.zornproj')
    check('offline diff of the wrapping step changes only the step',
          fill['changed'] == ['work_queue.step'] and fill['base_ir_hash'] == FOUR['ir_hash'] and fill['migration'] is None)
    _, filling = commit('wrapping step', s1, fill['text'], fill['ir_hash'], FOUR['state_type_hash'])
    wrapped = oracle_state('four slots fill, refuse and wrap')
    wait_state('wrapping step is live', lambda v: v['rejected'] == wrapped['state']['rejected'])
    s2 = saved_source('filling.zorn')
    agent.edit(WS + '/cell.zorn', wrap_step(), STEP_SEED)
    unfill = agent.diff('filling.zorn', WS + '/queue.zornproj')
    check('restoring the step returns to the four-slot program',
          unfill['ir_hash'] == FOUR['ir_hash'] and unfill['changed'] == ['work_queue.step'])
    _, base = commit('restored step', s2, unfill['text'], FOUR['ir_hash'], FOUR['state_type_hash'])
    observed('wrapped four-slot queue', wrapped, base)

    # --- 3. the one-literal resize --------------------------------------------------------------
    agent.edit(WS + '/' + EDIT['member'], EDIT['old'] + '\n', EDIT['new'] + '\n')
    rc, packed, _ = agent.run([agent.env['ZORN'], 'pack', WS + '/queue.zornproj'])
    check('the edited workspace differs from the four-slot project in exactly the declaration',
          rc == 0 and packed == (EXTENTS / EIGHT['program']).read_text()
          and packed == four_text.replace(EDIT['old'].strip(), EDIT['new'].strip()))
    rc, out, _ = agent.run([agent.env['ZORN'], '--json', 'diff', 'adopted.zorn', WS + '/queue.zornproj'])
    check('offline diff refuses the resize without a migration',
          rc != 0 and json.loads(out)['error']['code'] == 'E_MIGRATE_UNDERIVABLE')
    resize = agent.diff('adopted.zorn', WS + '/queue.zornproj', '--migrate', WS + '/' + MIGRATION)
    pin = EXPECT['patch']
    check('offline diff with the project migration is the oracle patch at the exact four-slot base',
          resize['base_ir_hash'] == FOUR['ir_hash'] and resize['ir_hash'] == EIGHT['ir_hash']
          and {k: resize[k] for k in pin} == pin and not LOCAL_AUTHORITY & resize.keys()
          and resize['migration']['from_state_hash'] == FOUR['state_type_hash']
          and resize['migration']['to_state_hash'] == EIGHT['state_type_hash']
          and 'old.items.len' in resize['text'] and 'caps:' not in resize['text'])

    # A stale pair whose hash is current: the patch derived from the adoption reply after two
    # commits returned the program to the same hash.
    before, ledger, held = g.facts(), journals(), state()
    stale = request(s1, resize['text'])
    error = g.agent('submit', stale, rc=4)['error']
    check('stale commit_id with the current ir_hash is refused before build',
          error['code'] == 'E_PATCH_STALE_BASE' and s1['ir_hash'] == before[1] and s1['commit_id'] < before[0])
    check('stale resize leaves head, grants, state and journals unchanged, no receipt',
          g.facts() == before and state() == held and journals() == ledger and unknown(stale))

    # A migration that traps on the wrapped ring rolls back to the four-slot generation.
    s3 = saved_source('base.zorn')
    agent.write('trap.zorn', TRAPPING.format(ir=s3['ir_hash'], layout=FOUR['state_type_hash']))
    bad = agent.diff('base.zorn', WS + '/queue.zornproj', '--migrate', 'trap.zorn')
    check('offline diff accepts the trapping migration (the trap depends on live state)',
          bad['ir_hash'] == EIGHT['ir_hash'] and bad['base_ir_hash'] == s3['ir_hash'] == FOUR['ir_hash'])
    params = request(s3, bad['text'])
    trap_ref = {'proposal_id': proposal_id(params)}
    failed = g.agent('submit', params, rc=4)
    trapped = g.agent('proposal', trap_ref)['result']
    check('trapping migration is refused and rolled back with a failed receipt',
          failed['error']['code'] == 'E_MIGRATION_TRAP' and trapped['status'] == 'failed'
          and trapped['error']['code'] == 'E_MIGRATION_TRAP')
    observed('after the trapping migration', wrapped, before)
    added = journals()[1]
    check('trapping migration left no host commit', added.startswith(ledger[1])
          and all(json.loads(r)['type'] != 'commit' for r in added[len(ledger[1]):].splitlines()))

    # The edit is derived again from one fresh reply; an old edit is never renewed with it.
    s4 = saved_source('base.zorn')
    check('the failed migration did not move the head', (s4['commit_id'], s4['ir_hash']) == before[:2])
    again = agent.diff('base.zorn', WS + '/queue.zornproj', '--migrate', WS + '/' + MIGRATION)
    check('the resize derived from the fresh reply is the same ordinary patch',
          again['text'] == resize['text'] and again['base_ir_hash'] == s4['ir_hash'])
    verified = g.agent('verify', request(s4, again['text'], nonce=False))['result']
    check('verify of the resize adds no capability and changes nothing',
          verified['ir_hash'] == EIGHT['ir_hash'] and verified['added_caps'] == [] and g.facts() == before)

    # Activation with a disconnected agent: the reply is discarded on the actual stream.
    params = request(s4, again['text'])
    ref = {'proposal_id': proposal_id(params)}
    frame = json.dumps({'v': 2, 'id': 'resize', 'method': 'submit', 'params': params}) + '\n'
    g.demo.run('agent', ['/usr/bin/python3', '-I', '-c',
               "import os, socket, sys; s = socket.socket(fileno=int(os.environ['AGENT_FD'])); "
               "s.shutdown(socket.SHUT_RD); s.sendall(sys.argv[1].encode()); s.shutdown(socket.SHUT_WR)", frame],
               pass_fd=g.daemon['agent_end'].fileno(), env=g.agent_env(), cwd=g.home)
    head_path = store[1].with_name('HEAD')
    published = wait_for(g, NAME + 'disconnected resize publishes its host commit',
                         lambda: published_commit_id(head_path, before[0]))
    g.stop_daemon(signal.SIGKILL)
    g.start_daemon(initial=False)
    deadline = time.monotonic() + 30
    while g.agent('inspect')['result']['status'] != 'ready':
        if time.monotonic() >= deadline:
            check('recovered service is ready (timed out)', False)
        time.sleep(0.02)
    receipt = g.agent('proposal', ref)['result']
    commits = [r for r in rows(store[1])
               if r['type'] == 'commit' and r['note'] == 'managed:' + ref['proposal_id']]
    check('fresh delegation finds the disconnected resize committed once', len(commits) == 1)
    row = commits[0]
    check('receipt matches the published commit and its parent',
          receipt == {**ref, 'status': 'committed', 'commit_id': row['seq'], 'generation': row['gen']}
          and row['seq'] == published and row['parent'] == before[0] and row['migrated'] is True)
    resized = (row['seq'], EIGHT['ir_hash'], before[2], EIGHT['state_type_hash'])
    check('the resize changes the state type hash and keeps the grants',
          (row['seq'], row['ir_hash'], row['grants'], row['state_type_hash']) == g.facts() == resized
          and resized[3] != before[3])
    observed('resized queue after disconnect and recovery', oracle_state('one-literal resize keeps the logical order'),
             resized)
    review = g.operator_call('review', ref)['result']
    check('operator review shows the exact resize with no capability to approve',
          review['source'] == again['text'] and review['added_caps'] == []
          and review['candidate_ir_hash'] == EIGHT['ir_hash'] and review['base_commit'] == s4['commit_id'])
    s5 = g.agent('source')['result']
    check('live source is the packed eight-slot project and keeps `.len` and `[0; _]`',
          s5['text'] == (EXTENTS / EIGHT['program']).read_text() and (s5['commit_id'], s5['ir_hash']) == resized[:2]
          and 'state.items.len' in s5['text'] and '[0; _]' in s5['text'] and '[i64; 8]' in s5['text'])
    error = g.agent('submit', request(s4, again['text']), rc=4)['error']
    check('the resize pair is stale after its commit', error['code'] == 'E_PATCH_STALE_BASE' and g.facts() == resized)

    g.stop_daemon()
    g.start_daemon(initial=False)
    observed('resized queue after durable reopen', oracle_state('one-literal resize keeps the logical order'), resized)
    check('reopened resize and failed-migration receipts are durable', g.agent('proposal', ref)['result'] == receipt
          and g.agent('proposal', trap_ref)['result'] == trapped)
    check('the service never needed the agent workspace',
          all(str(ws) not in p.read_text(errors='replace') for p in Path(g.store).rglob('*') if p.is_file()))
