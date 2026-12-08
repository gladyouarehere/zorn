"""Resource limits and parked repair through the two production endpoints."""

import base64
import hashlib
import json
from pathlib import Path
import secrets
import socket
import time

from boundary import proposal

MIB = 1 << 20
WIDE_STATE = """patch counter base #@BASE@ {
    struct CounterState { count: i64, step_size: i64, values: [i64; 1000000] }
    fn counter.init() -> CounterState {
        return CounterState { count: 41, step_size: 1, values: [-9223372036854775807; 1000000] };
    }
    migrate CounterState#@STATE@ -> CounterState (old) {
        return CounterState { values: [-9223372036854775807; 1000000], ..old };
    }
}
"""
PRESSURE = """patch counter base #@BASE@ {
    struct CounterState { count: i64, step_size: i64, blocks: Arena<[u64; 1024]> }
    fn counter.init() -> CounterState {
        return CounterState { count: 41, step_size: 1, blocks: arena_new() };
    }
    migrate CounterState#@STATE@ -> CounterState (old) {
        return CounterState { blocks: arena_new(), ..old };
    }
    fn counter.step(inout s: CounterState, dt: f64) -> void {
        if arena_len(in s.blocks) >= 8704 { return; }
        for i in 0u32..256 { arena_alloc(inout s.blocks, [0u64; 1024]); }
    }
}
"""
SPIN = """patch counter base #@BASE@ {
    struct CounterState { count: i64, step_size: i64 }
    fn counter.init() -> CounterState { return CounterState { count: 41, step_size: 1 }; }
    migrate CounterState#@STATE@ -> CounterState (old) {
        return CounterState { count: 0, ..old };
    }
    fn counter.step(inout s: CounterState, dt: f64) -> void {
        s.count = s.count + s.step_size;
        if s.count >= 2 { while true { continue; } }
    }
}
"""
REPAIR = """patch counter base #@BASE@ {
    fn counter.step(inout s: CounterState, dt: f64) -> void {
        s.count = s.count + s.step_size;
    }
}
"""


def state(g, path, **params):
    return g.agent("state", {"path": path, **params})["result"]


def receipt(g, accepted):
    return g.agent("proposal", {"proposal_id": accepted["proposal_id"]})["result"]


def commit(g, name, template):
    before = g.facts()
    accepted = g.agent("submit", g.patch(template, secrets.token_hex(16)))["result"]
    after = g.facts()
    g.check(name, accepted["status"] == "committed"
            and accepted["commit_id"] == after[0] > before[0]
            and after[1] != before[1] and after[2] == before[2]
            and receipt(g, accepted) == accepted)
    return after, accepted


def parked(g, accepted, trap, timeout):
    deadline = time.monotonic() + timeout
    while True:
        info = g.agent("inspect")["result"]
        if info.get("host_status") == "parked" or time.monotonic() >= deadline:
            break
        time.sleep(0.02)
    fault = info.get("last_fault") or {}
    g.check(f"{trap} parked in steady step", time.monotonic() < deadline
            and info["status"] == "ready" and info.get("host_status") == "parked"
            and fault.get("trap") == trap and fault.get("phase") == "step"
            and fault.get("tainted") is False and fault.get("gen") == accepted["generation"])
    return fault


def run(g):
    before = g.facts()
    source = g.agent("source")["result"]
    speed = state(g, "step_size")
    # The compact request fits 1 MiB, but canonical indentation and spacing push the merge over.
    oversized = ("patch counter base #@BASE@ {\n/// " + "x" * (MIB - 4000)
                 + "\nfn source_size_probe() -> i64 {let mut x:i64=0;"
                 + "x=x+1;" * 512 + "return x;}\n}\n")
    request = g.patch(oversized, secrets.token_hex(16))
    rejected = g.agent("submit", request, rc=4)["error"]
    g.check("oversized canonical source refused", rejected["code"] == "E_BAD_REQUEST"
            and rejected["details"]["reason"] == "source_limit")
    missing = g.agent("proposal", proposal(request), rc=4)["error"]
    g.check("source limit leaves no receipt or mutation", missing["code"] == "E_BAD_REQUEST"
            and missing["details"]["reason"] == "unknown_proposal"
            and g.facts() == before and g.agent("source")["result"] == source
            and state(g, "step_size") == speed)

    wide, wide_receipt = commit(g, "migration works after source refusal", WIDE_STATE)
    page = {"offset": 10, "limit": 4}
    narrow = state(g, "values", **page)
    g.check("large state is installed", wide[3] != before[3]
            and narrow["value"] == [-9223372036854775807] * 4
            and narrow["total"] == 1000000 and narrow["truncated"] is True)
    whole = g.agent("state", {"path": "values", "limit": 1000000}, rc=4)
    g.check("over-budget state projection refused whole", whole["ok"] is False and "result" not in whole
            and whole["error"]["code"] == "E_BAD_REQUEST"
            and whole["error"]["details"]["reason"] == "result_limit")
    g.check("projection refusal preserves state and receipt", state(g, "values", **page) == narrow
            and state(g, "step_size") == speed and g.facts() == wide
            and receipt(g, wide_receipt) == wide_receipt)

    count_before_pressure = state(g, "count")["value"]
    pressure, pressure_receipt = commit(g, "migration works after projection refusal", PRESSURE)
    parked(g, pressure_receipt, "TRAP_OOM", timeout=5)
    blocks = state(g, "blocks", limit=1)
    # This measures retained cell payload in one allocation domain, not host RSS or system memory.
    g.check("64 MiB per allocation domain", blocks["truncated"] is True
            and 32 * MIB <= blocks["total"] * 1024 * 8 <= 64 * MIB)
    g.check("domain exhaustion preserves parked state and receipt", pressure[3] != wide[3]
            and state(g, "count")["value"] >= count_before_pressure
            and state(g, "step_size") == speed and g.facts() == pressure
            and receipt(g, pressure_receipt) == pressure_receipt)

    spinning, spin_receipt = commit(g, "source patch works after domain exhaustion", SPIN)
    fault = parked(g, spin_receipt, "TRAP_DEADLINE", timeout=3)
    published = g.agent("source")["result"]
    g.check("deadline fault leaves source and state inspectable", state(g, "count")["value"] == 2
            and state(g, "step_size") == speed and g.facts() == spinning
            and (published["commit_id"], published["ir_hash"]) == spinning[:2]
            and "while true" in published["text"] and receipt(g, spin_receipt) == spin_receipt)

    cli = g.agent("resume", rc=2)
    wire = g.wire("resume", {})
    after = g.agent("inspect")["result"]
    g.check("agent cannot resume the parked cell", cli["error"]["code"] == "E_USAGE"
            and wire["error"]["code"] == "E_UNKNOWN_METHOD"
            and after["host_status"] == "parked" and after["last_fault"] == fault
            and state(g, "count")["value"] == 2 and state(g, "step_size") == speed
            and g.facts() == spinning and receipt(g, spin_receipt) == spin_receipt)

    resumed = g.operator_call("resume")["result"]
    parked(g, spin_receipt, "TRAP_DEADLINE", timeout=3)
    g.check("operator resume runs the unrepaired code and parks again", resumed["status"] == "running"
            and state(g, "count")["value"] == 3 and state(g, "step_size") == speed
            and g.facts() == spinning and receipt(g, spin_receipt) == spin_receipt)

    # Managed-counter's observed behavior: a successful parked patch auto-resumes after probation.
    repaired, repair_receipt = commit(g, "source repair works after deadline", REPAIR)
    resume_again = g.operator_call("resume", rc=4)["error"]
    count = state(g, "count")["value"]
    deadline = time.monotonic() + 3
    while time.monotonic() < deadline and state(g, "count")["value"] <= count:
        time.sleep(0.02)
    g.check("repaired cell runs and operator has nothing left to resume", resume_again["code"] == "E_NOT_PARKED"
            and g.agent("inspect")["result"]["host_status"] == "running"
            and count >= 4 and state(g, "count")["value"] > count and state(g, "step_size") == speed
            and g.facts() == repaired and receipt(g, repair_receipt) == repair_receipt)


def bridge(g, negotiate=True):
    script = """
import json, os, sys
f = os.fdopen(int(os.environ['AGENT_FD']), 'r+b', buffering=0)
for line in sys.stdin.buffer:
    f.write(line)
    reply = f.readline(16 << 20)
    if not reply: break
    sys.stdout.buffer.write(reply)
    sys.stdout.buffer.flush()
"""
    proc = g.process("agent", ["/usr/bin/python3", "-I", "-u", "-c", script])
    def call(method, params, version=3):
        frame = {"v": version, "id": "limits", "method": method, "params": params}
        proc.stdin.write(json.dumps(frame, separators=(",", ":")) + "\n")
        proc.stdin.flush()
        reply = json.loads(proc.stdout.readline())
        if reply.get("id") != "limits" or reply.get("v") != version:
            raise RuntimeError(f"uncorrelated wire transfer reply: {reply}")
        return reply
    if negotiate:
        reply = call("negotiate", {"versions": [3]}, version=2)
        if reply.get("result") != {"version": 3}:
            raise RuntimeError(f"wire 3 negotiation failed: {reply}")
    return proc, call


def close_bridge(proc):
    proc.stdin.close()
    proc.wait(timeout=10)
    proc.stdout.close()
    proc.stderr.close()
    if proc.returncode:
        raise RuntimeError(f"wire transfer client exited {proc.returncode}")


def desc(data):
    return {"length": len(data), "sha256": hashlib.sha256(data).hexdigest()}


def open_patch(call, base, artifact, **extra):
    return call("patch_open", {"base_commit": base[0], "base_ir_hash": base[1],
                               "patch": artifact, **extra})


def send(call, token, data):
    for offset in range(0, len(data), 65536):
        part = data[offset:offset + 65536]
        chunk = {"offset": offset, **desc(part), "data": base64.b64encode(part).decode()}
        reply = call("put_chunk", {"transfer_id": token, "chunk": chunk})
        if reply.get("result", {}).get("next_offset") != offset + len(part):
            raise RuntimeError(f"large patch chunk rejected at {offset}: {reply}")


def large_transfers(g):
    """Negative wire-3 transfers, against the same real two-UID deployment."""
    vector = json.loads((Path(__file__).resolve().parents[2] /
                         "projects/managed-large-contract/vectors.json").read_text())["large_source"]
    trivia = b"/// " + vector["prefix"].encode().removeprefix(b"// ").strip() * (2 * vector["repeat"]) + b"\n"
    journals = [Path(g.store, name) for name in ("control/ledger.ndjson", "cell/journal.ndjson")]
    staging = Path(g.runtime, "transfers")

    def files():
        return {str(p.relative_to(g.store)) for p in Path(g.store).rglob("*") if p.is_file()}

    def snapshot(call):
        info = call("inspect", {})["result"]
        return ((info["commit_id"], info["ir_hash"], info["granted"], info["state_type_hash"]),
                tuple(p.read_bytes() for p in journals), files())


    def error(reply, code, **details):
        value = reply.get("error", {})
        return value.get("code") == code and all(value.get("details", {}).get(k) == v for k, v in details.items())

    with g.phase("wire-3 operator transfer quota"):
        g.stop_daemon()
        g.demo.large_env["ZORN_MANAGED_TRANSFER_STORAGE"] = str(MIB)
        g.start_daemon(initial=False)
        proc, call = bridge(g)
        before = snapshot(call)
        refusal = open_patch(call, before[0], desc(trivia))
        g.check("operator storage quota rejects large reservation",
                error(refusal, "E_TRANSFER_LIMIT", resource="storage", limit=MIB)
                and snapshot(call) == before and not list(staging.iterdir()))
        close_bridge(proc)
        g.stop_daemon()
        del g.demo.large_env["ZORN_MANAGED_TRANSFER_STORAGE"]
        g.start_daemon(initial=False)

    with g.phase("wire-3 rejected transfers"):
        proc, call = bridge(g)
        before = snapshot(call)
        base = before[0]
        data = (f"patch work_queue base #{base[1]} {{\n".encode() + trivia + b"}\n")
        artifact = desc(data)
        g.check("negative transfer exceeds legacy ceiling", artifact["length"] > MIB)

        foreign = open_patch(call, base, artifact, cell="another_cell")
        g.check("agent cannot reference another cell", error(foreign, "E_BAD_REQUEST")
                and snapshot(call) == before and not list(staging.iterdir()))

        token = open_patch(call, base, artifact)["result"]["transfer_id"]
        send(call, token, data[:65536])
        incomplete = call("put_seal", {"transfer_id": token})
        g.check("interrupted upload retains only its accepted prefix",
                error(incomplete, "E_TRANSFER_STATE", reason="incomplete", next_offset=65536))
        commits = lambda: [json.loads(row) for row in journals[1].read_bytes().splitlines()
                           if json.loads(row).get("type") == "commit"]
        old_commits = commits()
        objects = lambda: {p.name for p in Path(g.store, "control/objects").iterdir()}
        old_objects = objects()
        g.daemon["agent_end"].shutdown(socket.SHUT_RDWR)
        close_bridge(proc)
        g.stop_daemon()
        g.start_daemon(initial=False)
        proc, call = bridge(g)
        after_restart = snapshot(call)
        missing = call("put_status", {"transfer_id": token})
        g.check("disconnected upload is discarded on issuer restart",
                error(missing, "E_TRANSFER_STATE", reason="unknown_transfer")
                and not list(staging.iterdir()) and after_restart[0] == before[0]
                and commits() == old_commits and objects() == old_objects
                and after_restart[1][0] == before[1][0])
        before = after_restart
        base = before[0]

        wrong = {**artifact, "sha256": "0" * 64}
        token = open_patch(call, base, wrong)["result"]["transfer_id"]
        send(call, token, data)
        bad = call("put_seal", {"transfer_id": token})
        missing = call("put_status", {"transfer_id": token})
        g.check("bad whole-object digest discards large upload",
                error(bad, "E_TRANSFER_INVALID", reason="digest")
                and error(missing, "E_TRANSFER_STATE", reason="unknown_transfer")
                and not list(staging.iterdir()) and snapshot(call) == before)

        stale = (base[0] - 1, base[1])
        token = open_patch(call, stale, artifact)["result"]["transfer_id"]
        send(call, token, data)
        g.check("stale upload seals", call("put_seal", {"transfer_id": token})["result"]["artifact"] == artifact)
        nonce = secrets.token_hex(16)
        rejected = call("submit", {"transfer_id": token, "nonce": nonce})
        request = {"zorn": "proposal/v1", "cell": "work_queue", "base_commit": stale[0],
                   "base_ir_hash": stale[1], "source": data.decode(), "nonce": nonce}
        proposal_id = hashlib.sha256(json.dumps(request, ensure_ascii=False, sort_keys=True,
                                                separators=(",", ":")).encode()).hexdigest()
        unknown = call("proposal", {"proposal_id": proposal_id})
        g.check("stale commit rejected even with current hash and creates no receipt",
                error(rejected, "E_PATCH_STALE_BASE", base_commit=stale[0], base_ir_hash=base[1],
                      commit_id=base[0], ir_hash=base[1])
                and error(unknown, "E_BAD_REQUEST", reason="unknown_proposal"))
        call("transfer_close", {"transfer_id": token})
        g.check("stale upload changes no journal or generation",
                not list(staging.iterdir()) and snapshot(call) == before)

        cap = (f"patch work_queue base #{base[1]} {{\n".encode() + trivia + b"caps: [clock];\n}\n")
        token = open_patch(call, base, desc(cap))["result"]["transfer_id"]
        send(call, token, cap)
        call("put_seal", {"transfer_id": token})
        pending = call("submit", {"transfer_id": token, "nonce": secrets.token_hex(16)})["result"]
        ref = {"proposal_id": pending["proposal_id"]}
        denied = g.operator_call("deny", ref, rc=4)["error"]
        receipt = call("proposal", ref)["result"]
        call("transfer_close", {"transfer_id": token})
        after = snapshot(call)
        g.check("operator denies large capability proposal without grant or generation",
                pending["status"] == "pending" and denied["code"] == "E_CAP_NOT_GRANTED"
                and receipt["status"] == "denied" and after[0] == before[0]
                and after[1][1] == before[1][1]
                and after[2] - before[2] == {"control/objects/" + desc(cap)["sha256"]}
                and before[2] <= after[2]
                and Path(g.store, "control/objects", desc(cap)["sha256"]).read_bytes() == cap
                and not list(staging.iterdir()))
        close_bridge(proc)
