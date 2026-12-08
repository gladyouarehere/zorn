#!/usr/bin/env python3
"""Guest side of the cold-restart fixture (DESIGN.md §10.5).

Runs on an ordinary Arch Linux guest as the unprivileged operator. `wait` and `observe`
need no privilege. `bootstrap` and `reopen` re-exec through a user namespace in which exactly two identities exist: the operator and the first subordinate
UID of /etc/subuid (100000 in the pinned image). Inside it they reuse the production
supervisor, the host stack-profile record and the §8.5.1 isolation of
examples/managed-counter/launcher.py; only the demo's tmpfs store mount is replaced by the
caller-provided ext4 mount. No workspace is written to the read-only source share.

The controller (tests/reboot/vm.py) invokes `wait`, `bootstrap`, `reopen` and reads the
JSON object they print on stdout.
"""

import argparse
import getpass
import hashlib
import json
import os
import shutil
import socket
import subprocess
import sys
import time
import traceback

CELL = "counter"
TOOLS = ("bwrap", "cc", "nm", "objdump", "newuidmap", "unshare", "setpriv", "mount", "findmnt", "readelf")
TRUSTED = ("zorn", "zornd", "zorn-build-job", "zorn-build-worker")
MARKER = "boot-marker"


class Failure(Exception):
    pass


def sha256_file(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for block in iter(lambda: f.read(1 << 20), b""):
            h.update(block)
    return h.hexdigest()


def subid(path, user, uid):
    try:
        with open(path) as f:
            for line in f:
                name, start, count = line.strip().split(":")
                if name in (user, str(uid)) and int(count) > 0:
                    return int(start)
    except OSError:
        pass
    raise Failure(f"no subordinate range for {user} in {path}")


def identity_check(operator_uid, agent_uid, operator_gid=None, agent_gid=None):
    if operator_uid == 0 or agent_uid == 0:
        raise Failure("operator and agent must be non-root")
    if operator_uid == agent_uid:
        raise Failure("operator and agent must be distinct UIDs")
    if operator_gid is not None and agent_gid is not None:
        if operator_gid == 0 or agent_gid == 0 or operator_gid == agent_gid:
            raise Failure("operator and agent must be distinct non-root GIDs")


def findmnt(work):
    out = subprocess.run(["findmnt", "-no", "UUID,FSTYPE,SOURCE", "-T", work],
                         check=True, capture_output=True, text=True).stdout.strip()
    fields = out.split()
    return {"uuid": fields[0], "fstype": fields[1], "source": fields[2]} if len(fields) >= 3 else {}


def marker_read(work):
    path = os.path.join(work, MARKER)
    try:
        with open(path, encoding="utf-8") as f:
            return [json.loads(line) for line in f if line.strip()]
    except FileNotFoundError:
        return []


def marker_append(work, boot_id, role):
    path = os.path.join(work, MARKER)
    with open(path, "a", encoding="utf-8") as f:
        f.write(json.dumps({"boot_id": boot_id, "role": role}, sort_keys=True) + "\n")
        f.flush()
        os.fsync(f.fileno())
    fd = os.open(os.path.dirname(path), os.O_RDONLY)
    try:
        os.fsync(fd)
    finally:
        os.close(fd)
    return marker_read(work)


def journal_observation(store):
    observed = {}
    for name, path in (("ledger", os.path.join(store, "control", "ledger.ndjson")),
                       ("cell", os.path.join(store, "cell", "journal.ndjson"))):
        try:
            with open(path, "rb") as f:
                data = f.read()
        except FileNotFoundError:
            observed[name] = {"bytes": 0, "sha256": None, "records": 0, "last_seq": None}
            continue
        lines = [line for line in data.split(b"\n") if line]
        try:
            last = json.loads(lines[-1]) if lines else {}
            if not isinstance(last, dict):
                last = {}
        except ValueError:
            last = {}
            observed_partial = True
        else:
            observed_partial = data and not data.endswith(b"\n")
        observed[name] = {"bytes": len(data), "sha256": hashlib.sha256(data).hexdigest(),
                          "records": len(lines), "last_seq": last.get("seq"),
                          "partial": bool(observed_partial)}
    return observed


def journal_text(store):
    """The raw complete-prefix journals the independent oracle parses itself."""
    captured = {}
    for name, relative in (("cell", os.path.join("cell", "journal.ndjson")),
                           ("control", os.path.join("control", "ledger.ndjson"))):
        try:
            with open(os.path.join(store, relative), "rb") as f:
                captured[name] = f.read().decode("utf-8")
        except FileNotFoundError:
            captured[name] = ""
    return captured


def read_boot_id():
    with open("/proc/sys/kernel/random/boot_id") as f:
        return f.read().strip()



def build_id(path):
    out = subprocess.run(["readelf", "-n", path], check=True, capture_output=True, text=True).stdout
    for line in out.splitlines():
        if "Build ID:" in line:
            return line.split("Build ID:", 1)[1].strip()
    raise Failure(f"no build ID in {path}")


def wait(args):
    """Wait for the ext4 store, the source share and the isolation tools."""
    deadline = time.monotonic() + args.timeout
    last = ""
    while time.monotonic() < deadline:
        try:
            mount = findmnt(args.work)
            missing = [tool for tool in TOOLS if not shutil.which(tool)]
            if mount.get("fstype") != "ext4":
                raise Failure(f"store is not on ext4: {mount}")
            if args.store_uuid and mount.get("uuid") != args.store_uuid:
                raise Failure(f"store UUID {mount.get('uuid')} != {args.store_uuid}")
            if missing:
                raise Failure("missing tools: " + ", ".join(missing))
            if not os.path.isdir(os.path.join(args.src, "examples", "managed-counter")):
                raise Failure(f"source share is not mounted at {args.src}")
            if not os.access(args.work, os.W_OK):
                raise Failure(f"{args.work} is not writable by uid {os.getuid()}")
            boot_id = read_boot_id()
            marker_append(args.work, boot_id, "wait")
            print(json.dumps({"ok": True, "uid": os.getuid(), "boot_id": boot_id, **mount}, sort_keys=True))
            return 0
        except (Failure, OSError, subprocess.CalledProcessError) as e:
            last = str(e)
            time.sleep(1)
    raise Failure(f"guest did not become ready: {last}")


class RebootDemo:
    """The managed-counter launcher without its tmpfs store; the store already lives on ext4."""

    def __init__(self, args):
        self.args = args
        self.src = os.path.realpath(args.src)
        sys.path.insert(0, os.path.join(self.src, "examples", "managed-counter"))
        from launcher import Demo, DemoError, parse_ids  # the unchanged production fixture
        self.Demo, self.DemoError, self.parse_ids = Demo, DemoError, parse_ids
        operator, agent = parse_ids(args.operator), parse_ids(args.agent)
        identity_check(operator[0], agent[0], operator[1], agent[1])
        self.demo = Demo(argparse.Namespace(
            example=os.path.join(self.src, "examples", "managed-counter"),
            work=os.path.realpath(args.work), bin_dir=args.bin_dir, host=args.host,
            operator=args.operator, agent=args.agent,
            operator_home=os.path.expanduser("~"), quota="0"))
        self.demo.check_namespace()

    def _install(self, source, target, mode):
        if os.path.isfile(target) and sha256_file(target) == sha256_file(source):
            os.chmod(target, mode)
            return
        tmp = target + ".new"
        shutil.copy2(source, tmp)
        os.chmod(tmp, mode)
        os.replace(tmp, target)

    def provision(self):
        d, args = self.demo, self.args
        # Traversable, not listable: the agent reaches only its kit and its home (§8.5.1).
        os.chmod(d.work, 0o711)
        for path in (d.op_dir, d.bin, d.store_fs, d.logs, os.path.join(d.op_dir, "tmp"), d.home):
            os.makedirs(path, mode=0o700, exist_ok=True)
            os.chmod(path, 0o700)
        os.makedirs(d.kit, mode=0o755, exist_ok=True)
        os.chmod(d.kit, 0o755)
        for name in TRUSTED:
            self._install(os.path.join(args.bin_dir, name), os.path.join(d.bin, name), 0o500)
        for suffix in ("", ".profile", ".evidence.json"):
            source = args.host + suffix
            if os.path.exists(source):
                self._install(source, os.path.join(d.bin, "zorn-host" + suffix),
                              0o400 if suffix else 0o500)
        self._install(os.path.join(d.args.example, "counter.zorn"),
                      os.path.join(d.op_dir, "counter.zorn"), 0o400)
        for name in ("agent.sh", "patch_migrate.zorn", "patch_speed.zorn", "patch_repair.zorn"):
            self._install(os.path.join(d.args.example, name), os.path.join(d.kit, name), 0o444)
        self._install(os.path.join(args.bin_dir, "zorn"), os.path.join(d.kit, "zorn"), 0o555)
        for path in (d.op_dir, d.bin, d.store_fs, d.logs, os.path.join(d.op_dir, "tmp")):
            os.chown(path, *self.parse_ids(args.operator))
        for root, dirs, files in os.walk(d.op_dir):
            for name in dirs + files:
                os.lchown(os.path.join(root, name), *self.parse_ids(args.operator))
        for name in os.listdir(d.kit):
            os.chown(os.path.join(d.kit, name), *self.parse_ids(args.operator))
        os.chown(d.home, *self.parse_ids(args.agent))
        os.chmod(d.home, 0o700)

    def call_raw(self, role, method, params=None, timeout=120, agent_fd=None):
        d = self.demo
        if role == "agent":
            fd = d.daemon["agent_end"].fileno() if agent_fd is None else agent_fd
            argv = [os.path.join(d.kit, "zorn"), "--json", "managed", "--fd", str(fd), method]
            env, cwd, pass_fd = dict(d.agent_env()), d.home, fd
            env["AGENT_FD"] = str(fd)
        else:
            argv = [os.path.join(d.bin, "zorn"), "--json", "operator", "--socket",
                    os.path.join(d.runtime, "operator.sock"), method]
            env, cwd, pass_fd = d.operator_env(), d.op_dir, None
        proc = d.spawn(role, argv, pass_fd=pass_fd, env=env, cwd=cwd, stdin=subprocess.PIPE,
                       stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
        try:
            out, err = proc.communicate("{}" if params is None else json.dumps(params), timeout=timeout)
        finally:
            if proc.poll() is None:
                proc.kill()
                proc.wait()
        try:
            envelope = json.loads(out) if out.strip() else None
        except ValueError:
            envelope = None
        return proc.returncode, envelope, err

    def call(self, role, method, params=None, timeout=120):
        rc, envelope, err = self.call_raw(role, method, params, timeout)
        if rc != 0 or not envelope or not envelope.get("ok"):
            detail = json.dumps(envelope.get("error")) if envelope else err[-1200:]
            raise Failure(f"{role} {method} exited {rc}: {detail}")
        return envelope["result"]

    def facts(self):
        head = self.call("agent", "inspect")
        source = self.call("agent", "source")
        return head, source

    def evidence(self, role, head, source):
        d = self.demo
        boot_id = read_boot_id()
        stat = os.statvfs(d.store_fs)
        uids = {}
        for who in ("operator", "agent"):
            proc = d.spawn(who, ["/usr/bin/id", "-u"], env={"PATH": "/usr/bin:/bin"},
                           stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
            out, _ = proc.communicate(timeout=10)
            uids[who] = int(out.strip())
        return {
            "role": role, "boot_id": boot_id, "cell": CELL, "kernel": os.uname().release,
            "uid": {**uids, "process": os.getuid()},
            "store": findmnt(d.store_fs),
            "store_bytes": stat.f_frsize * stat.f_blocks,
            "host_sha256": sha256_file(os.path.join(d.bin, "zorn-host")),
            "profile_sha256": sha256_file(os.path.join(d.bin, "zorn-host.profile")),
            "profile": open(os.path.join(d.bin, "zorn-host.profile")).read().splitlines(),
            "loaded": {name: build_id(path) for name, path in (
                ("ld-linux-x86-64.so.2", "/usr/lib/ld-linux-x86-64.so.2"),
                ("libc.so.6", "/usr/lib/libc.so.6"), ("libm.so.6", "/usr/lib/libm.so.6"))},
            "status": head.get("status"), "host_status": head.get("host_status"),
            "commit_id": head.get("commit_id"), "ir_hash": head.get("ir_hash"),
            "state_type_hash": head.get("state_type_hash"), "granted": head.get("granted"),
            "restored_tick": head.get("restored_tick"),
            "source_sha256": hashlib.sha256(source["text"].encode()).hexdigest(),
            "source_bytes": len(source["text"].encode()),
            "marker": marker_read(d.store_fs), "store_journals": journal_observation(d.store),
        }

    def bootstrap(self):
        self.provision()
        self.demo.probe_sandbox()
        self.demo.start_daemon(initial=True)
        self.demo.agent_step("whoami")
        self.demo.agent_step("isolation", os.path.join(self.demo.runtime, "operator.sock"),
                             self.demo.store, str(self.demo.daemon["pid"]))
        head, source = self.facts()
        if head.get("status") != "ready" or head.get("host_status") != "running":
            raise Failure(f"bootstrap did not reach a ready host: {head}")
        template = open(os.path.join(self.demo.kit, "patch_migrate.zorn")).read()
        text = template.replace("{{ir_hash}}", source["ir_hash"]) \
                       .replace("{{type_hash:CounterState}}", head["state_type_hash"])
        params = {"base_commit": head["commit_id"], "base_ir_hash": source["ir_hash"], "source": text}
        verified = self.call("agent", "verify", params)
        if verified.get("added_caps"):
            raise Failure(f"verify requested caps: {verified}")
        checkpoint = self.call("operator", "checkpoint")
        marker_append(self.demo.store_fs, read_boot_id(), "bootstrap")
        observed = self.evidence("bootstrap", head, source)
        self.demo.stop_daemon()
        observed["verify_ir_hash"] = verified["ir_hash"]
        observed["verify_added_caps"] = verified["added_caps"]
        observed["checkpoint"] = {"bytes": checkpoint["bytes"], "tick": checkpoint["tick"]}
        observed["store_journals"] = journal_observation(self.demo.store)
        return observed

    def reopen(self, expect, hold):
        self.provision()
        self.demo.probe_sandbox()
        self.demo.start_daemon(initial=False)
        head, source = self.facts()
        observed = self.evidence("reopen", head, source)
        failures = []
        for key in ("commit_id", "ir_hash", "state_type_hash"):
            if expect.get(key) is not None and head.get(key) != expect[key]:
                failures.append(f"{key}: {head.get(key)} != {expect[key]}")
        if expect.get("source_sha256") and observed["source_sha256"] != expect["source_sha256"]:
            failures.append("source text changed")
        if expect.get("verify_ir_hash") and head.get("ir_hash") == expect["verify_ir_hash"]:
            failures.append("verify candidate was installed")
        marker_append(self.demo.store_fs, observed["boot_id"], "reopen")
        observed["marker"] = marker_read(self.demo.store_fs)
        observed["expect_failures"] = failures
        if hold:
            print(json.dumps({"ok": True, "result": observed}, sort_keys=True), flush=True)
            while True:
                time.sleep(60)
        self.demo.stop_daemon()
        observed["store_journals"] = journal_observation(self.demo.store)
        return observed

    # --- v0.6 unclean cuts (tk-28459a) ------------------------------------------------

    def bind_fixtures(self):
        """Bind the oracle's marker cell, its ext4 path and its capability-free seed."""
        sys.path.insert(0, os.path.join(self.src, "tests", "reboot"))
        import oracle
        self.exp = oracle.Expectations.load()
        self.marker_setup()
        return self.demo

    @staticmethod
    def outcome(envelope):
        if envelope is None:
            return None
        return envelope["result"] if envelope.get("ok") else envelope["error"]

    def boot_facts(self, boot, observations, journals):
        d = self.demo
        uids = {}
        for who in ("operator", "agent"):
            proc = d.spawn(who, ["/usr/bin/id", "-u"], env={"PATH": "/usr/bin:/bin"},
                           stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
            out, _ = proc.communicate(timeout=10)
            uids[who] = int(out.strip())
        return {
            "boot_id": boot, "uids": uids, "store": findmnt(d.store_fs),
            "host_sha256": sha256_file(os.path.join(d.bin, "zorn-host")),
            "profile_sha256": sha256_file(os.path.join(d.bin, "zorn-host.profile")),
            "observations": observations, "journals": journals,
        }

    def proposal_params(self, role, head):
        text = self.exp.source(role, head["ir_hash"], head["state_type_hash"])
        params = {"base_commit": head["commit_id"], "base_ir_hash": head["ir_hash"], "source": text}
        return params, self.exp.proposal_id(role, head["commit_id"], head["ir_hash"],
                                            head["state_type_hash"])

    def lost_submit(self, params):
        """Send one real submit, discard exactly its reply, keep the daemon and stream."""
        d = self.demo
        cli_end, proxy = socket.socketpair()
        fd = cli_end.fileno()
        env = dict(d.agent_env())
        env["AGENT_FD"] = str(fd)
        proc = d.spawn("agent", [os.path.join(d.kit, "zorn"), "--json", "managed",
                                 "--fd", str(fd), "submit"],
                       pass_fd=fd, env=env, cwd=d.home, stdin=subprocess.PIPE,
                       stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
        cli_end.close()
        daemon = d.daemon["agent_end"]
        requests, replies = proxy.makefile("rb"), daemon.makefile("rb")
        try:
            proc.stdin.write(json.dumps(params))
            proc.stdin.close()
            while True:
                request = requests.readline()
                if not request:
                    raise Failure("the agent client closed before submitting")
                daemon.sendall(request)
                reply = replies.readline()
                if not reply:
                    raise Failure("the daemon closed before answering")
                if json.loads(request).get("method") == "submit":
                    break  # the only lost reply
                proxy.sendall(reply)
            proxy.shutdown(socket.SHUT_WR)
        finally:
            requests.close()
            replies.close()
            proxy.close()
        out, err = proc.communicate(timeout=120)
        try:
            envelope = json.loads(out) if out.strip() else None
        except ValueError:
            envelope = None
        return proc.returncode, envelope, err

    def wait_commit(self, proposal_id, timeout=120):
        path = os.path.join(self.demo.store, "cell", "journal.ndjson")
        note = "managed:" + proposal_id
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            try:
                with open(path, encoding="utf-8") as f:
                    for line in f:
                        if not line.endswith("\n"):
                            continue
                        try:
                            row = json.loads(line)
                        except ValueError:
                            continue
                        if row.get("note") == note:
                            return row
            except FileNotFoundError:
                pass
            time.sleep(0.02)
        raise Failure(f"no published commit for managed:{proposal_id}")

    def seed_unclean(self, case, hold):
        """One seed boot: act, record causal observations, and hold for the external cut."""
        d = self.bind_fixtures()
        self.demo.probe_sandbox()
        self.demo.start_daemon(initial=True)
        boot = read_boot_id()
        observations = []
        head = self.call("agent", "inspect")
        source = self.call("agent", "source")
        state = self.call("agent", "state")
        observations += [self.observed(boot, "inspect", head),
                         self.observed(boot, "source", source),
                         self.observed(boot, "state", state)]
        if case != "unclean_never_sent":
            verify, repair_id = self.proposal_params("repair", head)
            observations.append(self.observed(boot, "verify",
                                              self.call("agent", "verify", verify), "repair"))
            submit = dict(verify, nonce=self.exp.nonce("repair"))
            if case == "unclean_lost_reply":
                rc, envelope, err = self.lost_submit(submit)
                error = self.outcome(envelope)
                if rc != 3 or not error or error.get("code") != "E_TRANSPORT" \
                        or error.get("details", {}).get("proposal_id") != repair_id:
                    raise Failure(f"the submit reply was not lost as required ({rc}): {envelope} {err[-400:]}")
                observations.append(self.observed(boot, "submit", error, "repair"))
                self.wait_commit(repair_id)
            else:
                observations.append(self.observed(boot, "submit",
                                                  self.call("agent", "submit", submit), "repair"))
            repaired = self.call("agent", "inspect")
            observations += [self.observed(boot, "inspect", repaired),
                             self.observed(boot, "state", self.call("agent", "state"))]
            if case == "unclean_pending":
                verify, capability_id = self.proposal_params("capability", repaired)
                rc, envelope, err = self.call_raw("agent", "proposal", {"proposal_id": capability_id})
                unknown = self.outcome(envelope)
                if rc != 4 or not unknown or unknown.get("details", {}).get("reason") != "unknown_proposal":
                    raise Failure(f"the capability was not unknown before submit ({rc}): {envelope} {err[-400:]}")
                observations.append(self.observed(boot, "proposal", unknown, "capability"))
                observations.append(self.observed(boot, "verify",
                                                  self.call("agent", "verify", verify), "capability"))
                receipt = self.call("agent", "submit",
                                    dict(verify, nonce=self.exp.nonce("capability")))
                observations.append(self.observed(boot, "submit", receipt, "capability"))
                observations.append(self.observed(boot, "inspect", self.call("agent", "inspect")))
                observations.append(self.observed(boot, "checkpoint",
                                                  self.call("operator", "checkpoint")))
            elif case == "unclean_approved":
                # The operator's decision and its commit are acknowledged before the cut.
                verify, capability_id = self.proposal_params("capability", repaired)
                observations.append(self.observed(boot, "verify",
                                                  self.call("agent", "verify", verify), "capability"))
                pending = self.call("agent", "submit",
                                    dict(verify, nonce=self.exp.nonce("capability")))
                if pending.get("proposal_id") != capability_id or pending.get("status") != "pending":
                    raise Failure(f"the capability did not wait for approval: {pending}")
                observations.append(self.observed(boot, "submit", pending, "capability"))
                approved = self.call("operator", "approve", {"proposal_id": capability_id})
                observations.append(self.observed(boot, "decision", approved, "capability",
                                                  "approved"))
                receipt = self.call("agent", "proposal", {"proposal_id": capability_id})
                if receipt.get("status") != "committed":
                    raise Failure(f"the approved capability did not commit: {receipt}")
                observations.append(self.observed(boot, "proposal", receipt, "capability"))
                observations.append(self.observed(boot, "checkpoint",
                                                  self.call("operator", "checkpoint")))
                observations += [self.observed(boot, "inspect", self.call("agent", "inspect")),
                                 self.observed(boot, "state", self.call("agent", "state"))]
        result = self.boot_facts(boot, observations, journal_text(d.store))
        if hold:
            print(json.dumps({"ok": True, "result": result}, sort_keys=True), flush=True)
            while True:
                time.sleep(60)
        return result

    def reopen_unclean(self, case):
        """One reopen boot: capture the surviving prefix first, then query before mutating."""
        d = self.bind_fixtures()
        prior = journal_text(d.store)
        self.demo.probe_sandbox()
        root = self.root_commit(prior["cell"])
        repair_id = self.exp.proposal_id("repair", root["seq"], root["ir_hash"],
                                         root["state_type_hash"])
        repair = self.commit_with_note(prior["cell"], repair_id)
        cap_base = repair or root
        capability_id = self.exp.proposal_id("capability", cap_base["seq"], cap_base["ir_hash"],
                                             cap_base["state_type_hash"])
        unsent_id = self.exp.proposal_id("unsent", root["seq"], root["ir_hash"],
                                         root["state_type_hash"])
        self.demo.start_daemon(initial=False)
        boot = read_boot_id()
        observations = []
        head = self.call("agent", "inspect")
        observations += [self.observed(boot, "inspect", head),
                         self.observed(boot, "source", self.call("agent", "source")),
                         self.observed(boot, "state", self.call("agent", "state"))]
        for role, pid in (("repair", repair_id), ("capability", capability_id),
                          ("unsent", unsent_id)):
            if role == "capability" and case not in ("unclean_pending", "unclean_approved"):
                continue
            if role == "repair" and case == "unclean_never_sent":
                continue
            if role == "unsent" and case != "unclean_never_sent":
                continue
            rc, envelope, err = self.call_raw("agent", "proposal", {"proposal_id": pid})
            reply = self.outcome(envelope)
            if reply is None:
                raise Failure(f"proposal {role} query returned nothing: {err[-400:]}")
            observations.append(self.observed(boot, "proposal", reply, role))
        self.demo.stop_daemon()
        result = self.boot_facts(boot, observations, journal_text(d.store))
        result["prior"] = prior
        return result

    @staticmethod
    def rows(raw):
        rows = []
        for line in raw.split("\n"):
            if not line:
                continue
            try:
                row = json.loads(line)
            except ValueError:
                continue  # a torn tail is not evidence
            if isinstance(row, dict):
                rows.append(row)
        return rows

    def root_commit(self, raw):
        for row in self.rows(raw):
            if row.get("type") == "commit" and row.get("parent") is None:
                return row
        raise Failure("the surviving cell journal has no root commit")

    def commit_with_note(self, raw, proposal_id):
        note = "managed:" + proposal_id
        for row in self.rows(raw):
            if row.get("type") == "commit" and row.get("note") == note:
                return row
        return None
    # --- the orderly cold-restart scenario (tests/reboot/clean.py) ----------------------

    def fixture_path(self, name):
        return os.path.join(self.src, "tests", "reboot", "fixtures", name)

    def fixture_doc(self):
        with open(self.fixture_path("expectations.json"), encoding="utf-8") as f:
            return json.load(f)

    def marker_setup(self):
        """Provision without the demo's tmpfs and select the marker cell fixtures."""
        self.provision()
        d = self.demo
        d.cell = "marker"
        d.store = os.path.join(d.store_fs, d.cell)
        d.seed = os.path.join(d.op_dir, "seed.zorn")
        self._install(self.fixture_path("seed.zorn"), d.seed, 0o400)

    def patch_source(self, name, base_ir, state_hash):
        with open(self.fixture_path(name), encoding="utf-8") as f:
            text = f.read()
        text = text.replace("{{ir_hash}}", base_ir) \
                   .replace("{{type_hash:MarkState}}", state_hash)
        if "{{" in text:
            raise Failure(f"unbound placeholder in {name}")
        return text

    def observed(self, boot, op, reply, role=None, decision=None):
        item = {"boot": boot, "op": op, "reply": reply}
        if role is not None:
            item["proposal"] = role
        if decision is not None:
            item["decision"] = decision
        return item

    def clean_seed(self):
        """Seed once, submit the checked repair and capability edit, checkpoint, stop."""
        self.marker_setup()
        doc = self.fixture_doc()
        d = self.demo
        self.demo.probe_sandbox()
        self.demo.start_daemon(initial=True)
        boot = read_boot_id()
        observed = []
        head = self.call("agent", "inspect")
        source = self.call("agent", "source")
        observed += [self.observed(boot, "inspect", head),
                     self.observed(boot, "source", source),
                     self.observed(boot, "state", self.call("agent", "state"))]
        if head.get("status") != "ready" or head.get("commit_id") is None:
            raise Failure(f"the seed did not reach a ready head: {head}")
        if head.get("granted") != doc["seed"]["grants"]:
            raise Failure(f"the seed started with grants {head.get('granted')}")
        repair = {"base_commit": head["commit_id"], "base_ir_hash": source["ir_hash"],
                  "source": self.patch_source("repair.zorn", source["ir_hash"], head["state_type_hash"])}
        observed.append(self.observed(boot, "verify", self.call("agent", "verify", repair), "repair"))
        receipt = self.call("agent", "submit", dict(repair, nonce=doc["nonces"]["repair"]))
        observed.append(self.observed(boot, "submit", receipt, "repair"))
        repair_head = self.call("agent", "inspect")
        repair_source = self.call("agent", "source")
        observed += [self.observed(boot, "inspect", repair_head),
                     self.observed(boot, "state", self.call("agent", "state"))]
        capability = {"base_commit": repair_head["commit_id"], "base_ir_hash": repair_source["ir_hash"],
                      "source": self.patch_source("log.zorn", repair_source["ir_hash"],
                                                  repair_head["state_type_hash"])}
        observed.append(self.observed(boot, "verify", self.call("agent", "verify", capability),
                                      "capability"))
        pending = self.call("agent", "submit", dict(capability, nonce=doc["nonces"]["capability"]))
        observed.append(self.observed(boot, "submit", pending, "capability"))
        observed.append(self.observed(boot, "inspect", self.call("agent", "inspect")))
        approved = self.call("operator", "approve", {"proposal_id": pending["proposal_id"]})
        observed.append(self.observed(boot, "decision", approved, "capability", "approved"))
        observed.append(self.observed(boot, "proposal", self.call(
            "agent", "proposal", {"proposal_id": pending["proposal_id"]}), "capability"))
        checkpoint = self.call("operator", "checkpoint")
        observed.append(self.observed(boot, "checkpoint", checkpoint))
        head = self.call("agent", "inspect")
        observed += [self.observed(boot, "inspect", head),
                     self.observed(boot, "state", self.call("agent", "state"))]
        evidence = self.evidence("seed", head, source)
        marker_append(d.store_fs, boot, "clean-seed")
        self.demo.stop_daemon()
        return {"evidence": evidence, "observations": observed,
                "journals": journal_text(d.store), "checkpoint": checkpoint}

    def clean_reopen(self, expect):
        """Reopen the same store without --initial and look receipts up read-only."""
        self.marker_setup()
        d = self.demo
        self.demo.probe_sandbox()
        self.demo.start_daemon(initial=False)
        boot = read_boot_id()
        head = self.call("agent", "inspect")
        source = self.call("agent", "source")
        observed = [self.observed(boot, "inspect", head),
                    self.observed(boot, "source", source),
                    self.observed(boot, "state", self.call("agent", "state"))]
        for role in ("repair", "capability"):
            pid = (expect or {}).get(role + "_id")
            if not pid:
                raise Failure(f"the controller did not supply the {role} proposal id")
            observed.append(self.observed(boot, "proposal", self.call(
                "agent", "proposal", {"proposal_id": pid}), role))
        evidence = self.evidence("reopen", head, source)
        marker_append(d.store_fs, boot, "clean-reopen")
        self.demo.stop_daemon()
        return {"evidence": evidence, "observations": observed,
                "journals": journal_text(d.store)}


def inside(argv):
    """Run after the user/mount namespace re-exec, with the operator+agent UID map."""
    p = argparse.ArgumentParser()
    p.add_argument("--src", required=True)
    p.add_argument("--work", required=True)
    p.add_argument("--host", required=True)
    p.add_argument("--bin-dir", required=True)
    p.add_argument("--operator", required=True)
    p.add_argument("--agent", required=True)
    p.add_argument("mode", choices=["bootstrap", "reopen", "clean-seed", "clean-reopen", "unclean-seed", "unclean-reopen"])
    p.add_argument("--expect-json", default="{}")
    p.add_argument("--hold", action="store_true")
    args = p.parse_args(argv)
    try:
        demo = RebootDemo(args)
        expect = json.loads(args.expect_json)
        if args.mode == "bootstrap":
            result = demo.bootstrap()
        elif args.mode == "reopen":
            result = demo.reopen(expect, args.hold)
        elif args.mode == "clean-seed":
            result = demo.clean_seed()
        elif args.mode == "clean-reopen":
            result = demo.clean_reopen(expect)
        elif args.mode == "unclean-seed":
            result = demo.seed_unclean(expect["case"], args.hold)
        else:
            result = demo.reopen_unclean(expect["case"])
    except Exception as e:
        error = {"ok": False, "error": str(e)}
        if os.environ.get("ZORN_REBOOT_DEBUG") == "1":
            error["trace"] = traceback.format_exc()
        print(json.dumps(error, sort_keys=True), flush=True)
        return 1
    if not args.hold:
        print(json.dumps({"ok": True, "result": result}, sort_keys=True), flush=True)
    return 0


def main(argv=None):
    argv = list(sys.argv[1:] if argv is None else argv)
    if argv and argv[0] == "observe":
        p = argparse.ArgumentParser()
        p.add_argument("command", choices=["observe"])
        p.add_argument("--store", required=True)
        args = p.parse_args(argv)
        print(json.dumps({"ok": True, "store_journals": journal_observation(args.store)}, sort_keys=True))
        return 0
    if argv and argv[0] == "wait":
        p = argparse.ArgumentParser()
        p.add_argument("command", choices=["wait"])
        p.add_argument("--work", default="/srv/zorn-store/work")
        p.add_argument("--src", default="/opt/zorn-src")
        p.add_argument("--store-uuid", default="")
        p.add_argument("--timeout", type=float, default=60)
        args = p.parse_args(argv)
        try:
            return wait(args)
        except Failure as e:
            print(json.dumps({"ok": False, "error": str(e)}, sort_keys=True))
            return 2
    if os.environ.get("ZORN_REBOOT_INSIDE") == "1":
        return inside(argv)
    p = argparse.ArgumentParser()
    p.add_argument("--src", required=True)
    p.add_argument("--work", required=True)
    p.add_argument("--host", required=True)
    p.add_argument("--bin-dir", required=True)
    p.add_argument("mode", choices=["bootstrap", "reopen", "clean-seed", "clean-reopen", "unclean-seed", "unclean-reopen"])
    p.add_argument("--expect-json", default="{}")
    p.add_argument("--hold", action="store_true")
    args = p.parse_args(argv)
    uid, gid = os.getuid(), os.getgid()
    user = getpass.getuser()
    agent_uid, agent_gid = subid("/etc/subuid", user, uid), subid("/etc/subgid", user, uid)
    identity_check(uid, agent_uid, gid, agent_gid)
    maps = [f"--map-users={uid}:{uid}:1", f"--map-users={agent_uid}:{agent_uid}:1",
            f"--map-groups={gid}:{gid}:1", f"--map-groups={agent_gid}:{agent_gid}:1"]
    env = dict(os.environ, ZORN_REBOOT_INSIDE="1")
    argv = ["/usr/bin/unshare", "--user", "--mount", "--keep-caps", *maps, "--",
            sys.executable, "-I", "-B", os.path.abspath(__file__), "--src", args.src,
            "--work", args.work, "--host", args.host, "--bin-dir", args.bin_dir,
            "--operator", f"{uid}:{gid}", "--agent", f"{agent_uid}:{agent_gid}", args.mode,
            "--expect-json", args.expect_json] + (["--hold"] if args.hold else [])
    os.execvpe("/usr/bin/unshare", argv, env)


if __name__ == "__main__":
    sys.exit(main())
