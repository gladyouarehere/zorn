"""Delegated navigation under the two real UIDs (DESIGN.md §8.8.3).

The agent holds only its delegated stream. It observes the published base, locates the counter's
step by name, reads exactly that declaration in bounded pages and its field writers, and then
edits it through the ordinary exact-base `verify` and `submit`. Checks: every answer names the
published commit and IR; a commit, a same-IR repair and a host relaunch make the old base stale
while a rolled-back, refused or unapproved proposal does not; frame queries, malformed, unbound
or oversized requests and the absent `exec`/`tick` paths are refused; reads write no journal and
show no private path; and the agent UID cannot see the operator's files at all.
"""
import json
from pathlib import Path
import secrets

NAME = 'navigation: '
SCHEMA = 'agentlang.navigation/v1'
STEP = {'kind': 'function', 'name': 'counter.step'}
COUNT = {'kind': 'field', 'name': 'CounterState.count'}
BODY = 's.count = s.count + s.step_size;'
EDITED = 's.count = s.count + s.step_size + s.step_size;'
# Traps on the first probation tick: the host rolls back to the previous generation.
ROLLBACK = '''patch counter base #{ir} {
    fn counter.step(inout s: CounterState, dt: f64) -> void {
        s.count = s.count + 9223372036854775807;
    }
}
'''


def request(base, query, **page):
    return dict(schema=SCHEMA, base=base, query=query, **page)


def run(g):
    files = [Path(g.store, name) for name in ('control/ledger.ndjson', 'cell/journal.ndjson')]
    journals = lambda: [p.read_bytes() for p in files]
    private = [g.store, g.store_fs, g.runtime, g.op_dir, g.bin, g.logs, g.args.operator_home]

    def check(label, condition, **observed):
        g.check(NAME + label, condition, **observed)

    def base():
        return g.agent('navigation_base')['result']['base']

    def navigate(params, rc=0):
        return g.agent('navigate', params, rc=rc)

    def refused(method, params, code, rc=4):
        reply = g.agent(method, params, rc=rc)
        return reply['ok'] is False and reply['error']['code'] == code, reply

    def template(name):
        return Path(g.args.example, 'patch_' + name + '.al').read_text()

    def anchored(text, at):
        layout = g.facts()[3]
        return dict(base_commit=at['commit_id'], base_ir_hash=at['ir_hash'],
                    source=text.replace('{{ir_hash}}', at['ir_hash']).replace('{{type_hash:CounterState}}', layout))

    # --- the agent observes the published base with nothing but its stream ---------------------
    ids = [g.result(g.process(role, ['/usr/bin/python3', '-I', '-c', 'import os; print(os.getuid())']), None, 0)
           for role in ('operator', 'agent')]
    check(f'operator uid {ids[0]} and agent uid {ids[1]} are distinct and unprivileged',
          ids == [g.demo.operator[0], g.demo.agent[0]] and ids[0] != ids[1] and 0 not in ids)
    probe = ('import json,os,sys\nseen = {}\nfor p in sys.argv[1:]:\n'
             '    try:\n        os.listdir(p) if os.path.isdir(p) else open(p, "rb").close(); seen[p] = True\n'
             '    except OSError:\n        seen[p] = False\nprint(json.dumps(seen))')
    paths = [*private, str(Path(g.runtime, 'operator.sock')), str(files[0]), str(files[1]), g.seed]
    seen = g.result(g.process('agent', ['/usr/bin/python3', '-I', '-c', probe, *paths]), None, 0)
    check('the agent UID cannot list or read any operator directory, socket, store or seed',
          set(seen) == set(paths) and not any(seen.values()), seen=seen)

    first = base()
    commit, ir, granted, _ = g.facts()
    check('navigation_base names the published commit and IR of this cell, with an opaque target',
          set(first) == {'target', 'generation', 'ir_hash', 'commit_id'} and (first['commit_id'], first['ir_hash']) == (commit, ir)
          and isinstance(first['generation'], int) and len(first['target']) == 33 and first['target'][0] == 'm')
    before = journals()

    # --- locate, read in pages and follow the field writers under that base ---------------------
    found = navigate(request(first, {'kind': 'symbols', 'name': 'step'}))['result']
    check('a symbol search locates exactly the counter step under the pinned base',
          found['status'] == 'ok' and found['total'] == 1 and found['base'] == first
          and found['items'][0]['def'] == STEP, found=found)
    start, end = found['items'][0]['span']
    source = g.agent('source')['result']
    declaration = source['text'].encode()[start:end].decode()
    pages, offset, text = 0, 0, ''
    while offset is not None:
        page = navigate(request(first, {'kind': 'snippet', 'def': STEP}, offset=offset, limit=16))['result']
        if len(page['text'].encode()) > 16 or page['base'] != first:
            check('every snippet page stays within its byte budget and base', False, page=page)
        text, offset, pages = text + page['text'], page['next_offset'], pages + 1
    check('bounded snippet pages reassemble exactly the declaration of the same published source',
          source['commit_id'] == commit and text == declaration and pages > 3
          and declaration.startswith('fn counter.step(') and BODY in declaration)
    writes = navigate(request(first, {'kind': 'accesses', 'def': COUNT, 'mode': 'write'}))['result']
    check('field writers name the step as a direct write',
          writes['status'] == 'ok' and [(r['function'], r['access']) for r in writes['items']] == [(STEP, 'direct')])
    other = navigate(request(first, {'kind': 'snippet', 'def': {'kind': 'function', 'name': 'other.step'}}))['result']
    check('a definition of another cell is not found', other['status'] == 'no_match' and other['span'] is None)

    ok, denied = refused('navigate', request(first, {'kind': 'visible_objects', 'frame': {'window': 'w', 'present': 1}}),
                         'E_NAVIGATION_DENIED')
    check('a frame query is denied without reporting a live base', ok and 'actual' not in denied['error']['details'])
    bad = []
    for extra in [{'source': 'patch counter base #0 {}'}, {'grant': ['log']}, {'limit': 65}, {'schema': 'v2'}]:
        reply = g.agent('navigate', dict(request(first, {'kind': 'symbols', 'name': 'step'}), **extra), rc=2)
        bad.append(reply['error']['code'] == 'E_USAGE')
        wire = g.wire('navigate', dict(request(first, {'kind': 'symbols', 'name': 'step'}), **extra))
        bad.append(wire['ok'] is False and wire['error']['code'] == 'E_BAD_REQUEST'
                   and wire['error']['details']['reason'] == 'invalid_params')
    check('unbound fields, wide pages and other schemas are refused locally and by the endpoint', all(bad), bad=bad)
    absent = [g.wire(m, {})['error']['code'] for m in ('exec', 'eval', 'call', 'tick', 'apply', 'review', 'approve')]
    check('no exec, tick or operator fallback on the delegated stream', set(absent) == {'E_UNKNOWN_METHOD'}, absent=absent)
    replies = json.dumps([found, writes, other, denied, source['commit_id']])
    check('navigation writes neither journal and shows no private path',
          journals() == before and not any(p in replies for p in private) and g.facts()[:3] == (commit, ir, granted))

    # --- an ordinary exact-base edit of the located definition ----------------------------------
    patch = 'patch counter base #{{ir_hash}} {\n' + declaration.replace(BODY, EDITED) + '\n}\n'
    edit = anchored(patch, first)
    checked = g.agent('verify', edit)['result']
    receipt = g.agent('submit', dict(edit, nonce=secrets.token_hex(16)))['result']
    second = base()
    check('the located definition is edited through exact-base verify and submit',
          checked['added_caps'] == [] and receipt['status'] == 'committed' and second['ir_hash'] == checked['ir_hash']
          and second['commit_id'] == receipt['commit_id'] and second['target'] == first['target'])
    ok, stale = refused('navigate', request(first, {'kind': 'symbols', 'name': 'step'}), 'E_NAVIGATION_STALE_BASE')
    check('after the commit the old base is stale with both bases reported',
          ok and stale['error']['details'] == {'expected': first, 'actual': second}, stale=stale)
    now = navigate(request(second, {'kind': 'snippet', 'def': STEP}))['result']
    check('the new base answers with the committed declaration', EDITED in now['text'] and now['base'] == second)
    ok, _ = refused('submit', dict(edit, nonce=secrets.token_hex(16)), 'E_PATCH_STALE_BASE')
    check('a submit on the old pair is refused as stale', ok and base() == second)

    # --- refused, rolled-back and unapproved proposals publish nothing --------------------------
    rolled = g.agent('submit', dict(anchored(ROLLBACK.replace('{ir}', '{{ir_hash}}'), second),
                                    nonce=secrets.token_hex(16)), rc=4)
    log = g.agent('submit', dict(anchored(template('log').replace('s.step_size * s.multiplier', 's.step_size'), second),
                                 nonce=secrets.token_hex(16)))['result']
    oversized = g.agent('submit', dict(anchored(patch, second), nonce=secrets.token_hex(16),
                                       source='//' + 'x' * (1 << 20)), rc=2)
    same = navigate(request(second, {'kind': 'snippet', 'def': STEP}))['result']
    check('a rolled-back, an unapproved and an oversized proposal leave the base answering',
          rolled['error']['code'] == 'E_PROBATION_TRAP' and log['status'] == 'pending'
          and oversized['error']['code'] == 'E_USAGE' and base() == second and same == now, rolled=rolled['error'], log=log)
    g.operator_call('deny', {'proposal_id': log['proposal_id']}, rc=4)

    # --- a same-IR repair and a host relaunch move the base -------------------------------------
    repair = g.agent('submit', dict(anchored(template('repair'), second), nonce=secrets.token_hex(16)))['result']
    third = base()
    ok, stale = refused('navigate', request(second, {'kind': 'symbols', 'name': 'step'}), 'E_NAVIGATION_STALE_BASE')
    check('a same-IR repair makes the old pair stale although its hash is current',
          repair['status'] == 'committed' and third['ir_hash'] == second['ir_hash']
          and third['commit_id'] != second['commit_id'] and ok and stale['error']['details']['actual'] == third)
    restarted = g.operator_call('restart')['result']
    fourth = base()
    ok, _ = refused('navigate', request(third, {'kind': 'symbols', 'name': 'step'}), 'E_NAVIGATION_STALE_BASE')
    again = navigate(request(fourth, {'kind': 'snippet', 'def': STEP}))['result']
    check('a relaunched host is a new target for the same durable commit',
          restarted['status'] == 'ready' and (fourth['commit_id'], fourth['ir_hash']) == (third['commit_id'], third['ir_hash'])
          and fourth['target'] != third['target'] and ok and again['text'] == now['text'])

    # --- an oversized line ends the stream without a correlated reply ---------------------------
    argv = ['/usr/bin/python3', '-I', '-c',
            'import os,sys; f=os.fdopen(int(os.environ["AGENT_FD"]),"r+b",buffering=0); '
            'f.write(sys.stdin.buffer.read()+b"\\n"); sys.stdout.buffer.write(f.readline(1<<20))']
    line = {'v': 2, 'id': 'huge', 'method': 'navigate',
            'params': request(fourth, {'kind': 'symbols', 'name': 'x' * (1 << 20)})}
    reply = g.result(g.process('agent', argv), line, 0)
    check('an oversized navigation line is refused without correlation',
          reply['id'] is None and reply['error']['details']['reason'] == 'invalid_line')
