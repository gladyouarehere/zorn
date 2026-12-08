"""Production-process recovery counterparts to the §8.5.1 model traces."""

import hashlib
import json
import os
from pathlib import Path
import secrets
import signal
import subprocess
import time


# Ticking changes count, but only a successful migration changes step_size.
HEADER = "patch counter base #{{ir_hash}} {\n"
MIGRATION = """    migrate CounterState#{{type_hash:CounterState}} -> CounterState (old) {
        return CounterState { step_size: old.step_size + 1, ..old };
    }
"""
REPAIR = HEADER + MIGRATION + "}\n"
GRANT = HEADER + """    extern "C" fn zorn_log_i64(v: i64) caps [log] -> void;
    caps: [log];
    fn counter.step(inout s: CounterState, dt: f64) caps [log] -> void {
        s.count = s.count + s.step_size;
        if s.count % 100 == 0 { zorn_log_i64(s.count); }
    }
""" + MIGRATION + "}\n"


def proposal(g, template):
    return g.patch(template, nonce=secrets.token_hex(16))


def query(params):
    identity = {"zorn": "proposal/v1", "cell": "counter", **params}
    encoded = json.dumps(identity, sort_keys=True, ensure_ascii=False, separators=(",", ":"))
    return {"proposal_id": hashlib.sha256(encoded.encode()).hexdigest()}


def rows(path):
    return [json.loads(row) for row in path.read_bytes().split(b"\n")[:-1]]


def paths(g):
    store = Path(g.demo.store)
    return store / "control/ledger.ndjson", store / "cell/journal.ndjson"


def matching_commits(g, proposal_id):
    return [r for r in rows(paths(g)[1])
            if r["type"] == "commit" and r["note"] == f"managed:{proposal_id}"]


def terminals(path, proposal_id):
    return [event["receipt"] for _, event, _ in rows(path)
            if event["op"] == "supervisor_finish" and event["receipt"]["proposal_id"] == proposal_id]


def state(g):
    return g.agent("state")["result"]["value"]


def step(g):
    return state(g)["step_size"]


def unchanged(g, label, base, size):
    g.check(label, g.facts() == base and step(g) == size)


def commit(g, label, params, before, size, receipt, granted=False):
    q = query(params)
    matches = matching_commits(g, q["proposal_id"])
    g.check(f"{label}: one host commit", len(matches) == 1)
    row = matches[0]
    head, ir_hash, grants, state_hash = g.facts()
    g.check(f"{label}: exact migration and receipt",
            receipt == {**q, "status": "committed", "commit_id": row["seq"], "generation": row["gen"]}
            and row["seq"] == head and row["parent"] == before[0] and row["migrated"]
            and (row["ir_hash"], row["grants"], row["state_type_hash"]) == (ir_hash, list(grants), state_hash)
            and state_hash == before[3] and step(g) == size + 1
            and (ir_hash != before[1] and list(grants) == ["log"] if granted
                 else ir_hash == before[1] and grants == before[2])
            and terminals(paths(g)[0], q["proposal_id"]) == [receipt])


def follow_up(g, label):
    before, size, params = g.facts(), step(g), proposal(g, REPAIR)
    receipt = g.agent("submit", params)["result"]
    commit(g, f"{label}: subsequent patch", params, before, size, receipt)
    return receipt


def wait_for(g, label, probe):
    deadline = time.monotonic() + 30
    while time.monotonic() < deadline:
        value = probe()
        if value:
            return value
        time.sleep(0.02)
    g.check(f"{label}: timed out", False)


def inspect(g):
    return g.agent("inspect")["result"]


def ready(g):
    wait_for(g, "host ready", lambda: inspect(g)["status"] == "ready")


def start(g, **extra):
    # The stock daemon clears the host/worker environment; only this launch gets the shim.
    demo = g.demo
    original = demo.operator_env
    if extra:
        demo.operator_env = lambda: {**original(), **extra}
    try:
        demo.start_daemon(initial=False)
    finally:
        if extra:
            demo.operator_env = original


def competing(g):
    base, size = g.facts(), step(g)
    grant, repair = proposal(g, GRANT), proposal(g, REPAIR)
    q = query(grant)
    pending = g.agent("submit", grant)["result"]
    unchanged(g, "competing approval has no live effect", base, size)
    g.check("competing proposals share the durable base",
            pending["status"] == "pending" and pending["proposal_id"] == q["proposal_id"]
            and grant["base_commit"] == repair["base_commit"] == base[0]
            and grant["base_ir_hash"] == repair["base_ir_hash"] == base[1])
    receipt = g.agent("submit", repair)["result"]
    commit(g, "same-hash winner", repair, base, size, receipt)
    head = g.facts()
    error = g.operator_call("approve", q, rc=4)["error"]
    failed = g.agent("proposal", q)["result"]
    g.check("competing approval is stale by commit, not hash",
            error["code"] == "E_PATCH_STALE_BASE" and failed["status"] == "failed"
            and failed["error"]["code"] == error["code"] and error["details"]["commit_id"] == receipt["commit_id"]
            and not matching_commits(g, q["proposal_id"]))
    unchanged(g, "stale competitor did not commit or grant", head, size + 1)
    follow_up(g, "competing updates")


def lost_response(g):
    base, size, params = g.facts(), step(g), proposal(g, REPAIR)
    q = query(params)
    demo = g.demo
    # Discard the response on the actual delegated stream from an agent-UID process.
    frame = json.dumps({"v": 2, "id": "lost-repair", "method": "submit", "params": params}) + "\n"
    demo.run("agent", ["/usr/bin/python3", "-I", "-c",
             "import os, socket, sys; s = socket.socket(fileno=int(os.environ['AGENT_FD'])); s.shutdown(socket.SHUT_RD); "
             "s.sendall(sys.argv[1].encode()); s.shutdown(socket.SHUT_WR)", frame],
             pass_fd=demo.daemon["agent_end"].fileno(), env=demo.agent_env(), cwd=demo.home)
    ledger, _ = paths(g)
    wait_for(g, "lost response terminal publication", lambda: terminals(ledger, q["proposal_id"]))
    published = g.operator_call("approve", q)["result"]  # Nonpending ID; never dispatches.
    demo.stop_daemon(signal.SIGKILL)
    start(g)
    ready(g)
    receipt = g.agent("proposal", q)["result"]
    g.check("fresh delegation returns the published lost receipt", receipt == published)
    commit(g, "lost-response repair", params, base, size, receipt)
    stable = g.facts()
    stale = {**params, "nonce": "0" * 32 if params["nonce"] != "0" * 32 else "1" * 32}
    g.check("lost repair with a fresh ID is stale",
            g.agent("submit", stale, rc=4)["error"]["code"] == "E_PATCH_STALE_BASE"
            and not matching_commits(g, query(stale)["proposal_id"]))
    g.check("lost repair with the same ID is not dispatched again", g.agent("submit", params)["result"] == receipt)
    unchanged(g, "lost-response retries preserved the repaired head", stable, size + 1)
    follow_up(g, "lost response")


def checkpoint_lag(g):
    receipt = follow_up(g, "checkpoint setup")
    base, size = g.facts(), step(g)
    mark = state(g)["count"]
    wait_for(g, "live count before checkpoint", lambda: state(g)["count"] >= mark + 3 * size)
    commit_tick = next(row["tick"] for row in rows(paths(g)[1]) if row["seq"] == base[0])
    checkpoint = g.operator_call("checkpoint")["result"]
    mark = state(g)["count"]
    wait_for(g, "live count after checkpoint", lambda: state(g)["count"] >= mark + 3 * size)
    crash_tree(g)
    start(g)
    ready(g)
    restored = inspect(g)
    later = [{k: r.get(k) for k in ("seq", "type", "reason", "tick")} for r in rows(paths(g)[1])
             if r["type"] == "checkpoint" and r.get("tick", 0) > checkpoint["tick"]]
    g.check("checkpoint restores its tick, not later live ticks",
            restored["restored_tick"] == checkpoint["tick"] > commit_tick and restored["skipped_exec"] == []
            and later == [],
            restored_tick=restored["restored_tick"], checkpoint_tick=checkpoint["tick"], commit_tick=commit_tick,
            skipped_exec=restored["skipped_exec"], later_checkpoints=later)
    unchanged(g, "checkpoint restore preserved stable state and head", base, size)
    g.check("checkpoint restore preserved receipt",
            g.agent("proposal", {"proposal_id": receipt["proposal_id"]})["result"] == receipt)
    follow_up(g, "checkpoint lag")


def stopped(pid):
    try:
        tasks = list(Path(f"/proc/{pid}/task").iterdir())
        # The state field follows the parenthesized comm, which may itself contain ") ".
        return bool(tasks) and all((t / "stat").read_text().rpartition(") ")[2].startswith("T") for t in tasks)
    except FileNotFoundError:
        return False


def crash_tree(g):
    """SIGKILL the daemon and its native writer together, as a power loss or the OOM killer would.

    Killing only the daemon races: the host may see EOF on its control stream before its
    PDEATHSIG arrives, and a supervisor disconnect is a clean shutdown that writes the §7.8
    final checkpoint at the live tick. A group-stopped host cannot act on that EOF.
    """
    pid = native_child(g)
    g.check("crash targets a running native writer", pid is not None)
    fd = os.pidfd_open(pid)
    try:
        # Recheck parent after obtaining the pidfd; a recycled PID cannot be signalled.
        g.check("freeze targets this gate's own native child",
                native_child(g) == pid and g.demo.daemon["proc"].poll() is None)
        signal.pidfd_send_signal(fd, signal.SIGSTOP)
        try:
            wait_for(g, "native writer stopped", lambda: stopped(pid))
        except BaseException:
            signal.pidfd_send_signal(fd, signal.SIGCONT)  # leave the gate's teardown a live host
            raise
        g.demo.stop_daemon(signal.SIGKILL)  # PDEATHSIG kills the stopped host; this waits for it
    finally:
        os.close(fd)


def native_child(g):
    proc = g.demo.daemon["proc"]
    if proc.poll() is not None:
        raise RuntimeError("gate daemon exited before native child lookup")
    daemon = proc.pid
    for child in Path(f"/proc/{daemon}/task/{daemon}/children").read_text().split():
        try:
            if Path(f"/proc/{child}/comm").read_text().strip() == "zorn-host":
                return int(child)
        except FileNotFoundError:
            pass
    return None


def crash_loop(g):
    committed = follow_up(g, "crash-loop setup")
    prior = {"proposal_id": committed["proposal_id"]}
    grant = proposal(g, GRANT)
    q = query(grant)
    pending = g.agent("submit", grant)["result"]
    g.check("crash-loop setup has a pending approval", pending["status"] == "pending")
    base, size = g.facts(), step(g)
    ledger, journal = paths(g)
    tick = next(r["tick"] for r in rows(journal) if r["seq"] == base[0])
    first = len(rows(ledger))
    last = None
    for _ in range(4):
        def replacement():
            pid = native_child(g)
            return pid if pid != last and pid and inspect(g)["status"] == "ready" else None

        pid = wait_for(g, "replacement native writer", replacement)
        fd = os.pidfd_open(pid)
        try:
            # Recheck parent after obtaining the pidfd; a recycled PID cannot be signalled.
            g.check("kill targets this gate's own native child",
                    native_child(g) == pid and g.demo.daemon["proc"].poll() is None)
            signal.pidfd_send_signal(fd, signal.SIGKILL)
        finally:
            os.close(fd)
        last = pid
    wait_for(g, "crash loop latched", lambda: inspect(g)["status"] == "crash_loop")
    restart_events = [e["event"] for _, e, _ in rows(ledger)[first:] if e["op"] == "restart"]
    g.check("three real writer replacement attempts are durable", restart_events == ["attempt"] * 3 + ["latch"])
    g.demo.stop_daemon()
    start(g)
    g.check("reopened latched daemon starts no native writer",
            inspect(g)["status"] == "crash_loop" and native_child(g) is None)
    g.check("receipts and review remain available while latched",
            g.agent("proposal", prior)["result"] == committed and g.agent("proposal", q)["result"] == pending
            and g.operator_call("review", q)["result"]["decision"] == "pending")
    g.check("latch rejects state and approval without granting",
            g.agent("state", rc=4)["error"]["code"] == "E_CELL_BUSY"
            and g.operator_call("approve", q, rc=4)["error"]["code"] == "E_CELL_BUSY")
    g.check("operator resets the persisted latch",
            g.operator_call("restart")["result"]["status"] == "ready" and inspect(g)["restored_tick"] == tick)
    unchanged(g, "operator reset restored pre-crash head and state", base, size)
    g.check("reset did not approve or replay an intent",
            g.agent("proposal", prior)["result"] == committed and g.agent("proposal", q)["result"] == pending
            and not matching_commits(g, q["proposal_id"]))
    g.check("operator retires pending crash-loop fixture",
            g.operator_call("deny", q, rc=4)["error"]["code"] == "E_CAP_NOT_GRANTED")
    follow_up(g, "crash-loop reset")


def cut_fixture(g):
    repo = Path(__file__).resolve().parents[3]
    hook = repo / "compiler/crates/zorn-cli/tests/support/managed_cut.c"
    work = Path(g.demo.op_dir) / "sync-cut"
    work.mkdir(mode=0o700)
    shim, obj, marker = (work / name for name in ("cut.so", "cut.o", "armed"))
    host = work / "zorn-host"
    profile = host.with_suffix(".profile")
    selected = (Path(g.demo.bin) / "zorn-host.profile").read_text()
    sanitizer = ("-fsanitize=address,undefined -fno-omit-frame-pointer -g -O1"
                 if "object libasan.so" in selected else "")
    cc = ["/usr/bin/cc", "-std=c17", "-Wall", "-Wextra", "-Werror"]
    # Same fixture as the focused Rust recovery test. Qualify the relink, never preload the host.
    for argv in ([*cc, "-fPIC", "-shared", hook, "-o", shim],
                 [*cc, "-c", f"-DTEST_HOST_MARKER={json.dumps(str(marker))}", hook, "-o", obj],
                 ["make", "-s", "-j4", "-C", repo / "runtime", f"BUILD={work}", f"SANITIZE={sanitizer}",
                  f"LDFLAGS=-Wl,--wrap=fsync {obj}", profile]):
        result = subprocess.run(argv, capture_output=True, text=True, timeout=60)
        if result.returncode:
            raise RuntimeError(f"building managed sync fixture: {result.stdout}{result.stderr}")
    g.check("relinked sync injector host qualified", profile.is_file())
    return marker, {"LD_PRELOAD": str(shim), "ZORN_TEST_SYNC_MARKER": str(marker), "ZORN_HOST": str(host)}


def retain(path, data):
    # Only called with the supervisor and any cell writer stopped. Use real journal prefixes.
    with path.open("wb") as file:
        file.write(data)
        file.flush()
        os.fsync(file.fileno())


def prefix(path, predicate, inclusive=False):
    data = path.read_bytes()
    offset = 0
    for row in data.splitlines(keepends=True):
        if predicate(json.loads(row)):
            return data[:offset + (len(row) if inclusive else 0)]
        offset += len(row)
    raise RuntimeError(f"missing cut row in {path.name}")


def check_recovery(g, label, params, base, size, status):
    q = query(params)
    receipt = g.agent("proposal", q)["result"]
    journals = paths(g)
    durable = tuple(path.read_bytes() for path in journals)
    g.check(f"{label}: recovered receipt", receipt["status"] == status and receipt["proposal_id"] == q["proposal_id"])
    if status == "committed":
        commit(g, label, params, base, size, receipt)
        base, size = g.facts(), size + 1
        retry = g.agent("submit", params)["result"]
        g.check(f"{label}: existing ID is not replayed", retry == receipt)
    else:
        retry = g.agent("submit", params, rc=4)["error"]
        g.check(f"{label}: absent commit is terminal and not replayed",
                retry["code"] == receipt["error"]["code"] == "E_STORE_WRITE"
                and retry["details"]["reason"] == receipt["error"]["details"]["reason"] == "not_committed"
                and not matching_commits(g, q["proposal_id"])
                and terminals(paths(g)[0], q["proposal_id"]) == [receipt])
    unchanged(g, f"{label}: retry preserved state and head", base, size)
    g.check(f"{label}: retry did not append to either journal",
            tuple(path.read_bytes() for path in journals) == durable)


def arm(marker, target, tag, action):
    written = marker.with_suffix(".tmp")
    written.write_text(f"{target}\n{tag}\n{action}")
    written.replace(marker)


def live_cuts(g):
    demo = g.demo
    demo.stop_daemon()
    marker, extra = cut_fixture(g)
    start(g, **extra)
    ready(g)
    ledger, journal = paths(g)
    for event, action, status in (
        ("agent_submit", "fail", "not_committed"),
        ("agent_submit", "after", "not_committed"),
        ("host", "before", "committed"),
        ("host", "after", "committed"),
        ("supervisor_finish", "before", "committed"),
        ("supervisor_finish", "after", "committed"),
    ):
        label = f"{event}/{action} sync cut"
        base, size, params = g.facts(), step(g), proposal(g, REPAIR)
        proposal_id = query(params)["proposal_id"]
        host_cut = event == "host"
        if host_cut and action == "before":
            checkpoint = journal.parent / "checkpoints" / f"{base[0]}.zornstate"
            parent_state = checkpoint.read_bytes()
        target, tag = (journal, f"managed:{proposal_id}") if host_cut else (ledger, f'"op":"{event}"')
        arm(marker, target, tag, action)
        reply = g.agent("submit", params, rc=3)["error"]
        g.check(f"{label}: reached journal boundary without success",
                not marker.exists() and reply["code"] == "E_TRANSPORT" and reply["details"]["proposal_id"] == proposal_id)
        if host_cut or action == "fail":
            reason = "dispatch_unresolved" if host_cut else "control_ledger_uncertain"
            g.check(f"{label}: unknown outcome, not a refusal", reply["details"]["reason"] == reason)
        else:
            g.check(f"{label}: cut terminated the isolated daemon", demo.daemon["proc"].wait(timeout=10) == 86)
            demo.stop_daemon()
            if event == "supervisor_finish" and action == "before":
                retain(ledger, prefix(ledger, lambda row: row[1].get("receipt", {}).get("proposal_id") == proposal_id))
            start(g, **extra)
        ready(g)
        check_recovery(g, label, params, base, size, status)
        if host_cut and action == "before":
            # The live pre-sync exit kept page-cache bytes. Reopen the other legal prefix,
            # losing the host commit and anything the first recovery subsequently wrote.
            demo.stop_daemon()
            retain(journal, prefix(journal, lambda row: row.get("note") == tag))
            retain(checkpoint, parent_state)
            retain(ledger, prefix(ledger, lambda row: row[1].get("intent", {}).get("proposal_id") == proposal_id,
                                  inclusive=True))
            start(g, **extra)
            ready(g)
            check_recovery(g, "host commit tail dropped", params, base, size, "not_committed")
        if host_cut or action == "fail":
            g.check(f"{label}: clear incident budget for next cut", g.operator_call("restart")["result"]["status"] == "ready")
        follow_up(g, label)

    for action in ("after", "before"):
        label = f"operator approval/{action} sync cut"
        base, size, params = g.facts(), step(g), proposal(g, GRANT)
        q = query(params)
        pending = g.agent("submit", params)["result"]
        g.check(f"{label}: fixture is pending", pending["status"] == "pending")
        arm(marker, ledger, '"op":"operator_approve"', action)
        reply = g.operator_call("approve", q, rc=3)["error"]
        g.check(f"{label}: no approval success before durable receipt",
                not marker.exists() and reply["code"] == "E_TRANSPORT" and reply["details"]["proposal_id"] == q["proposal_id"]
                and demo.daemon["proc"].wait(timeout=10) == 86)
        demo.stop_daemon()
        if action == "before":
            retain(ledger, prefix(ledger, lambda row: row[1]["op"] == "operator_approve"
                                  and row[1]["id"] == q["proposal_id"]))
        start(g, **extra)
        ready(g)
        unchanged(g, f"{label}: no host commit or grant", base, size)
        if action == "after":
            check_recovery(g, label, params, base, size, "not_committed")
            g.check(f"{label}: repeat operator approval does not dispatch",
                    g.operator_call("approve", q, rc=4)["error"]["details"]["reason"] == "not_committed"
                    and g.operator_call("review", q)["result"]["decision"] == "approved")
            follow_up(g, label)
        else:
            g.check(f"{label}: dropped approval leaves exact intent pending",
                    g.agent("proposal", q)["result"] == pending and not matching_commits(g, q["proposal_id"])
                    and g.operator_call("review", q)["result"]["decision"] == "pending")
            receipt = g.operator_call("approve", q)["result"]
            commit(g, f"{label}: new exact approval", params, base, size, receipt, granted=True)

    base, size = g.facts(), step(g)
    demo.stop_daemon()
    start(g)
    ready(g)
    unchanged(g, "stock selected host restored approved grant after cuts", base, size)
    g.check("stock restart preserved the approval receipt", g.agent("proposal", q)["result"] == receipt)
    follow_up(g, "stock host after sync cuts")


def run(g):
    competing(g)
    lost_response(g)
    checkpoint_lag(g)
    crash_loop(g)
    live_cuts(g)
