"""Large project handoff through the installed managed client and a real two-UID daemon."""
import hashlib
import json
import os
import socket
import select
from pathlib import Path
import secrets
import time

import limits
from launcher import descendants
from projects import Agent, CELL, ORACLE, STEP_SEED, copy_project, members
from recovery import matching_commits

MIB = 1 << 20
KIT = 'work-queue-large'
WS = 'ws-large'
# The same non-ASCII text used by the independent wire-3 vectors.
VECTORS = json.loads((Path(__file__).resolve().parents[2] / 'projects/managed-large-contract/vectors.json').read_text())
COMMENT = '// ' + VECTORS['large_source']['prefix'][3:].rstrip('\n') * 240000 + '\n'
JOB = 'fn queue_job(base: i64) -> i64 {\n    return base;\n}\n'
STEP = (JOB + '\nfn work_queue.step(inout s: QueueState, _dt: f64) -> void {\n    '
        + COMMENT + '''    let target: i64 = queue_job(101);
    if s.len == 0usize || s.items[s.head] != target {
        let _old: Option<i64> = queue_pop(inout s);
        let _new: bool = queue_push(inout s, target);
    }
}
''')


def prepare(g):
    with g.phase('large_project_pack') as metrics:
        project = Path(g.op_dir, KIT)
        copy_project(project, *g.demo.operator, 0o700, 0o600)
        cell = project / 'cell.zorn'
        text = cell.read_text()
        g.check('large project step anchor is unique', text.count(STEP_SEED) == 1)
        cell.write_text(text.replace(STEP_SEED, STEP))
        # Whitespace is project input, but not canonical source or IR.
        types = project / 'types.zorn'
        with types.open('a') as f:
            f.write(' ' * (8 * MIB))
        size = sum((project / name).stat().st_size for name in members())
        metrics['project_bytes'] = size
        g.check('large project input exceeds 8 MiB', size > 8 * MIB)
        kit = Path(g.kit, KIT)
        copy_project(kit, *g.demo.operator, 0o755, 0o444)
        for name in members():
            target = kit / name
            os.chmod(target, 0o644)
            target.write_bytes((project / name).read_bytes())
            os.chmod(target, 0o444)
        seed = Path(g.op_dir, 'large_work_queue.zorn')
        proc = g.process('operator', ['/bin/sh', '-c',
                         'umask 077; exec "$ZORN" pack "$1" > "$2"', 'sh',
                         str(project / 'queue.zornproj'), str(seed)])
        out, err = g.communicate(proc, timeout=180)
        g.check('operator packs large project', proc.returncode == 0, stdout=out[-1000:], stderr=err[-1000:])
        metrics['canonical_bytes'] = seed.stat().st_size
        g.check('canonical seed matches independent FIFO source above 1 MiB',
                seed.stat().st_size > MIB and seed.read_bytes() == ORACLE.read_bytes().replace(
                    STEP_SEED.encode(), STEP.encode()))
        g.demo.cell, g.demo.seed = CELL, str(seed)


def run(g):
    agent = Agent(g)
    agent.sh('cp -R "$KIT/$1" "$2" && chmod -R u+w "$2" && chmod 700 "$2"', KIT, WS)
    listener_path = Path(g.runtime, 'operator.sock')
    listener_inode = listener_path.stat().st_ino
    listener = socket.socket(socket.AF_UNIX)
    listener.connect(str(listener_path))
    fd = str(g.daemon['agent_end'].fileno())

    def cli(method, extra=(), params=None):
        proc = g.process('agent', [str(Path(g.kit, 'zorn')), '--json', 'managed', '--fd', fd,
                                   '--wire', '3', method, *extra])
        out, err = g.communicate(proc, json.dumps(params or {}), timeout=240)
        g.check('large managed ' + method + ' succeeds', proc.returncode == 0,
                stdout=out[-1500:], stderr=err[-1500:])
        return json.loads(out)

    def raw(method, params=None):
        reply = call(method, params or {})
        g.check('large wire request succeeds', reply.get('ok') is True, reply=reply)
        return reply['result']

    def host_identity():
        hosts = [pid for pid, (comm, _) in descendants(g.daemon['pid']).items() if comm == 'zorn-host']
        g.check('large project has one production host', len(hosts) == 1
                and Path(f'/proc/{hosts[0]}/exe').samefile(Path(g.bin, 'zorn-host')))
        pid = hosts[0]
        return pid, Path(f'/proc/{pid}/stat').read_text().rsplit(')', 1)[1].split()[19]

    def state_is(value, head):
        deadline = time.monotonic() + 30
        items = [0, 0, 0, 0]
        items[head] = value
        while time.monotonic() < deadline:
            state = raw('state')['value']
            if state == {'items': items, 'head': head, 'len': 1, 'rejected': 0}:
                return state
            time.sleep(.02)
        g.check('large project live state reaches ' + str(value), False)

    def submit(meta, patch):
        opened = limits.open_patch(call, (meta['base_commit'], meta['base_ir_hash']), meta['patch'])
        g.check('large patch opens', opened.get('ok') is True, reply=opened)
        ref = {'transfer_id': opened['result']['transfer_id']}
        limits.send(call, ref['transfer_id'], patch)
        g.check('large patch sealed', raw('put_seal', ref)['artifact'] == meta['patch'])
        receipt = raw('submit', {**ref, 'nonce': meta['nonce']})
        raw('transfer_close', ref)
        return receipt

    with g.phase('large_source_download') as metrics:
        saved = cli('source', ['--out', 'large-base.zorn'])
        bridge, call = limits.bridge(g, negotiate=False)
        base = saved['result']
        source = Path(g.home, 'large-base.zorn').read_bytes()
        metrics['canonical_bytes'] = len(source)
        g.check('downloaded source exactly equals packed operator seed', source == Path(g.seed).read_bytes()
                and base['artifact'] == {'length': len(source), 'sha256': hashlib.sha256(source).hexdigest()}
                and len(source) > MIB)
        before = raw('inspect')
        state_is(101, 0)
        g.check('source pair identifies live generation', (base['commit_id'], base['ir_hash']) ==
                (before['commit_id'], before['ir_hash']))
        agent.write('large-source.json', json.dumps(saved))
    g.check('large source uses bounded streamed wire frames',
            65536 < metrics['max_agent_message_bytes'] < MIB and metrics['agent_wire_bytes'] > len(source))

    with g.phase('large_prepare') as metrics:
        agent.edit(WS + '/cell.zorn', 'queue_job(101)', 'queue_job(202)')
        rc, out, err = agent.run([agent.env['ZORN'], '--json', 'prepare', 'large-source.json',
                                  'large-base.zorn', WS + '/queue.zornproj', '--base-source',
                                  'large-base.zorn', '--patch-out', 'large-patch.zorn',
                                  '--nonce', secrets.token_hex(16)])
        g.check('offline large patch preparation succeeds', rc == 0, stdout=out[-1500:], stderr=err[-1500:])
        prepared = json.loads(out)
        patch = Path(g.home, 'large-patch.zorn').read_bytes()
        metrics['patch_bytes'] = len(patch)
        g.check('targeted edit produces large exact-base patch', len(patch) > MIB
                and prepared['result']['patch'] == {'length': len(patch), 'sha256': hashlib.sha256(patch).hexdigest()}
                and prepared['result']['base_commit'] == base['commit_id']
                and prepared['result']['base_ir_hash'] == base['ir_hash']
                and b'queue_job(202)' in patch)
        rc, expected, err = agent.run([agent.env['ZORN'], 'pack', WS + '/queue.zornproj'])
        g.check('edited project packs', rc == 0, stderr=err[-1500:])

    identity = host_identity()
    with g.phase('large_submit') as metrics:
        receipt = submit(prepared['result'], patch)
        metrics['patch_bytes'] = len(patch)
        after = raw('inspect')
        state_is(202, 1)
        g.check('large edit commits in the same live host and listener', receipt['status'] == 'committed'
                and host_identity() == identity and listener_path.stat().st_ino == listener_inode
                and not select.select([listener], [], [], 0)[0] and after['commit_id'] == receipt['commit_id']
                and after['commit_id'] > base['commit_id'] and after['ir_hash'] != base['ir_hash'])
        commits = matching_commits(g, receipt['proposal_id'])
        g.check('large edit has one durable child commit', len(commits) == 1
                and commits[0]['seq'] == receipt['commit_id'] and commits[0]['parent'] == base['commit_id']
                and commits[0]['ir_hash'] == after['ir_hash'])
    g.check('large patch uses bounded streamed wire frames',
            65536 < metrics['max_agent_message_bytes'] < MIB and metrics['agent_wire_bytes'] > len(patch))

    with g.phase('large_review') as metrics:
        proc = g.process('operator', [str(Path(g.bin, 'zorn')), '--json', 'operator', '--socket',
                         str(listener_path), '--wire', '3', 'review', '--out', 'large-review.zorn'])
        out, err = g.communicate(proc, json.dumps({'proposal_id': receipt['proposal_id']}), timeout=240)
        g.check('operator reviews large patch', proc.returncode == 0, stdout=out[-1500:], stderr=err[-1500:])
        review = json.loads(out)['result']
        reviewed = Path(g.op_dir, 'large-review.zorn').read_bytes()
        metrics['review_bytes'] = len(reviewed)
        g.check('operator review reproduces exact submitted patch', reviewed == patch
                and review['approval']['patch'] == prepared['result']['patch']
                and review['receipt'] == receipt)

    with g.phase('small_targeted_submit') as metrics:
        edited_job = JOB.replace('return base;', 'return base + 101;')
        second_patch = f"patch {CELL} base #{after['ir_hash']} {{\n{edited_job}}}\n".encode()
        g.check('targeted FIFO helper patch is below 1 KiB', len(second_patch) < 1024)
        second_meta = {'base_commit': after['commit_id'], 'base_ir_hash': after['ir_hash'],
                       'patch': {'length': len(second_patch), 'sha256': hashlib.sha256(second_patch).hexdigest()},
                       'nonce': secrets.token_hex(16)}
        metrics['patch_bytes'] = len(second_patch)
        second = submit(second_meta, second_patch)
        final = raw('inspect')
        state = state_is(303, 2)
        commits = matching_commits(g, second['proposal_id'])
        g.check('second edit keeps the host and listener and extends lineage', second['status'] == 'committed'
                and host_identity() == identity and listener_path.stat().st_ino == listener_inode
                and not select.select([listener], [], [], 0)[0] and len(commits) == 1 and commits[0]['parent'] == after['commit_id']
                and commits[0]['seq'] == second['commit_id'] == final['commit_id']
                and final['ir_hash'] != after['ir_hash'])
        expected = expected.replace(JOB, edited_job)
    listener.close()
    limits.close_bridge(bridge)

    with g.phase('large_restart_source') as metrics:
        g.stop_daemon()
        g.start_daemon(initial=False)
        fd = str(g.daemon['agent_end'].fileno())
        reopened = cli('source', ['--out', 'large-after.zorn'])['result']
        bridge, call = limits.bridge(g, negotiate=False)
        actual = Path(g.home, 'large-after.zorn').read_bytes()
        metrics['canonical_bytes'] = len(actual)
        g.check('restart preserves exact edited source and lineage', actual == expected.encode()
                and reopened['artifact'] == {'length': len(actual), 'sha256': hashlib.sha256(actual).hexdigest()}
                and (reopened['commit_id'], reopened['ir_hash']) == (final['commit_id'], final['ir_hash'])
                and raw('proposal', {'proposal_id': second['proposal_id']}) == second
                and state_is(303, 2) == state)
    limits.close_bridge(bridge)
    limits.large_transfers(g)
