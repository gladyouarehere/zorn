#!/usr/bin/env python3
"""Trusted launcher of the two-principal managed-counter demo (DESIGN.md §8.5.1).

`run.sh` starts this file inside a fresh user and mount namespace in which exactly two host
identities exist: the operator's own UID and one subordinate UID from /etc/subuid for the
agent. The launcher keeps the namespace capabilities only to set up and tear down; every
principal process is started through `setpriv`, under its own UID, with no capabilities:

  * `zornd` and operator decisions run as the operator; the store is a size-bounded tmpfs
    (the operator-provisioned quota), runtime and store directories are operator-private 0700.
  * the agent runs as the subordinate UID with no_new_privs. Its only descriptor besides stdio
    is the other end of the stream that `zornd --agent-fd` received.

No setuid helper of this project, no network service, no credentials. Output is a transcript
tagged by principal; any unexpected result aborts with a non-zero exit after cleanup.
"""

import argparse
import json
import os
import shutil
import select
import signal
import socket
import subprocess
import sys
import time

CELL = "counter"
KIT_FILES = ["agent.sh", "patch_migrate.zorn", "patch_clock.zorn", "patch_log.zorn", "patch_speed.zorn",
             "patch_overflow.zorn", "patch_repair.zorn"]
TRUSTED = ["zornd", "zorn-build-job", "zorn-build-worker", "zorn"]


class DemoError(Exception):
    pass


def log(tag, text):
    for line in text.rstrip("\n").split("\n"):
        print(f"[{tag}] {line if line.isprintable() else ascii(line)}", flush=True)


def banner(text):
    print(f"\n=== {text} ===", flush=True)


def parse_ids(text):
    uid, gid = text.split(":")
    return int(uid), int(gid)


def proc_table():
    """pid -> (ppid, comm) for every visible process."""
    table = {}
    for name in os.listdir("/proc"):
        if not name.isdigit():
            continue
        try:
            with open(f"/proc/{name}/stat") as f:
                stat = f.read()
        except OSError:
            continue
        comm = stat[stat.index("(") + 1:stat.rindex(")")]
        fields = stat[stat.rindex(")") + 2:].split()
        table[int(name)] = (int(fields[1]), comm, fields[0])
    return table


def descendants(root):
    table = proc_table()
    found, frontier = {}, [root]
    while frontier:
        parent = frontier.pop()
        for pid, (ppid, comm, state) in table.items():
            if ppid == parent and pid not in found:
                found[pid] = (comm, state)
                frontier.append(pid)
    return found


def gone(pid):
    try:
        with open(f"/proc/{pid}/stat") as f:
            return f.read().rsplit(")", 1)[1].split()[0] == "Z"
    except OSError:
        return True


class Demo:
    ready_timeout = 75

    def __init__(self, args):
        self.args = args
        self.operator = parse_ids(args.operator)
        self.agent = parse_ids(args.agent)
        self.work = os.path.realpath(args.work)
        self.op_dir = os.path.join(self.work, "operator")
        self.bin = os.path.join(self.op_dir, "bin")
        self.store_fs = os.path.join(self.op_dir, "store")
        self.store = os.path.join(self.store_fs, CELL)
        # The cell and operator seed that a fresh store bootstraps from; the demo serves the counter.
        self.cell = CELL
        self.seed = os.path.join(self.op_dir, "counter.zorn")
        self.runtime = os.path.join(self.op_dir, "run")
        self.logs = os.path.join(self.op_dir, "log")
        self.kit = os.path.join(self.work, "kit")
        self.home = os.path.join(self.work, "agent")
        self.daemon = None
        self.generation = 0
        self.mounted = False

    # --- principals --------------------------------------------------------------------

    def spawn(self, who, argv, pass_fd=None, **kw):
        """Only stdio and the explicitly delegated descriptor cross the exec boundary."""
        uid, gid = self.operator if who == "operator" else self.agent
        wrap = ["/usr/bin/setpriv", f"--reuid={uid}", f"--regid={gid}", "--clear-groups",
                "--inh-caps=-all", "--ambient-caps=-all"]
        if who == "agent":
            wrap.append("--no-new-privs")

        kw.setdefault("stdin", subprocess.DEVNULL)
        return subprocess.Popen(wrap + ["--", *argv], pass_fds=() if pass_fd is None else (pass_fd,), **kw)

    def operator_env(self):
        return {"PATH": "/usr/bin:/bin", "LANG": "C.UTF-8", "HOME": self.args.operator_home,
                "TMPDIR": os.path.join(self.op_dir, "tmp"), "ZORN": os.path.join(self.bin, "zorn"),
                "OPERATOR_SOCKET": os.path.join(self.runtime, "operator.sock")}

    def agent_env(self):
        return {"PATH": "/usr/bin:/bin", "LANG": "C.UTF-8", "HOME": self.home, "TMPDIR": self.home,
                "ZORN": os.path.join(self.kit, "zorn"), "KIT": self.kit,
                "AGENT_FD": str(self.daemon["agent_end"].fileno())}

    def run(self, who, argv, pass_fd=None, env=None, cwd=None, background=False):
        proc = self.spawn(who, argv, pass_fd=pass_fd, env=env, cwd=cwd, stdout=subprocess.PIPE,
                          stderr=subprocess.STDOUT, text=True)
        if background:
            return proc
        out, _ = proc.communicate()
        log(who, out)
        if proc.returncode != 0:
            raise DemoError(f"{who} step {argv[1:]} failed with exit {proc.returncode}")
        return out

    def agent_step(self, *step, background=False):
        if self.daemon is None:
            raise DemoError("no agent channel")
        return self.run("agent", ["/bin/sh", os.path.join(self.kit, "agent.sh"), *step],
                        pass_fd=self.daemon["agent_end"].fileno(), env=self.agent_env(), cwd=self.home,
                        background=background)

    def operator_step(self, *step):
        return self.run("operator", ["/bin/sh", os.path.join(self.args.example, "operator.sh"), *step],
                        env=self.operator_env())

    # --- setup ---------------------------------------------------------------------------

    def check_namespace(self):
        with open("/proc/self/status") as f:
            caps = next(int(l.split()[1], 16) for l in f if l.startswith("CapEff:"))
        with open("/proc/sys/kernel/cap_last_cap") as f:
            full = (1 << (int(f.read()) + 1)) - 1
        if caps & full != full:
            raise DemoError("the launcher lacks its namespace capabilities; start it through run.sh")
        with open("/proc/self/uid_map") as f:
            rows = [tuple(map(int, l.split())) for l in f]
        host = {inner: outer for inner, outer, count in rows if count == 1}
        op, ag = host.get(self.operator[0]), host.get(self.agent[0])
        if op is None or ag is None or op == ag or 0 in (op, ag) or len(rows) != 2:
            raise DemoError(f"unexpected user namespace map {rows}; refusing to run both roles as one UID")
        log("launcher", f"operator = host uid {op}, agent = host uid {ag} (subordinate); no other identities exist here")

    def provision(self):
        op_uid, op_gid = self.operator
        ag_uid, ag_gid = self.agent
        if os.listdir(self.work):
            raise DemoError("the demo needs an empty private work directory")
        os.chmod(self.work, 0o711)  # traversable, not listable: the agent reaches only kit/ and its home
        for path in (self.op_dir, self.bin, self.store_fs, self.logs, os.path.join(self.op_dir, "tmp")):
            os.makedirs(path, mode=0o700, exist_ok=True)
            os.chmod(path, 0o700)
        # The audit/storage quota: the whole managed store (cell journal, generations, control
        # ledger) lives on a tmpfs of fixed size. Exhaustion fails closed in zornd.
        subprocess.run(["/usr/bin/mount", "-t", "tmpfs", "-o",
                        f"size={self.args.quota},nr_inodes=16384,mode=0700,uid={op_uid},gid={op_gid},nosuid,nodev",
                        "managed-counter-store", self.store_fs], check=True)
        self.mounted = True
        # Trusted production binaries: operator-owned read-only copies, outside any tree the
        # agent can write and outside the checkout (rebuilding it does not change this run).
        for name in TRUSTED:
            shutil.copy2(os.path.join(self.args.bin_dir, name), os.path.join(self.bin, name))
        # The host refuses to run without its stack qualification profile (DESIGN.md §7.4).
        for suffix in ("", ".profile", ".evidence.json"):
            if suffix == "" or os.path.exists(self.args.host + suffix):
                shutil.copy2(self.args.host + suffix, os.path.join(self.bin, "zorn-host" + suffix))
        shutil.copy2(os.path.join(self.args.example, "counter.zorn"), os.path.join(self.op_dir, "counter.zorn"))
        # The agent's kit: the release client and the patch templates, readable, not writable.
        os.makedirs(self.kit, mode=0o755)
        os.chmod(self.kit, 0o755)
        shutil.copy2(os.path.join(self.args.bin_dir, "zorn"), os.path.join(self.kit, "zorn"))
        for name in KIT_FILES:
            shutil.copy2(os.path.join(self.args.example, name), os.path.join(self.kit, name))
        for root, dirs, files in os.walk(self.op_dir):
            for name in dirs + files:
                os.lchown(os.path.join(root, name), op_uid, op_gid)
        for name in os.listdir(self.bin):
            os.chmod(os.path.join(self.bin, name), 0o400 if "." in name else 0o500)
        os.chmod(os.path.join(self.op_dir, "counter.zorn"), 0o400)
        for name in os.listdir(self.kit):
            os.chmod(os.path.join(self.kit, name), 0o555 if name == "zorn" else 0o444)
        os.chown(self.kit, op_uid, op_gid)
        for name in os.listdir(self.kit):
            os.chown(os.path.join(self.kit, name), op_uid, op_gid)
        os.makedirs(self.home, mode=0o700)
        os.chown(self.home, ag_uid, ag_gid)
        os.chmod(self.home, 0o700)

    def probe_sandbox(self):
        # The same shape as zornd's system profile: /usr read-only, the host's top-level
        # links or directories mirrored, a bounded scratch tmpfs, no network, no user namespaces.
        probe = ["/usr/bin/bwrap", "--unshare-all", "--unshare-user", "--disable-userns", "--die-with-parent",
                 "--ro-bind", "/usr", "/usr"]
        for top in ("/bin", "/sbin", "/lib", "/lib64"):
            if os.path.islink(top):
                probe += ["--symlink", os.readlink(top), top]
            elif os.path.isdir(top):
                probe += ["--ro-bind", top, top]
        probe += ["--size", "65536", "--tmpfs", "/job", "/usr/bin/true"]
        proc = self.spawn("operator", probe, env=self.operator_env(), stdout=subprocess.PIPE,
                          stderr=subprocess.STDOUT, text=True)
        out, _ = proc.communicate()
        if proc.returncode != 0:
            raise DemoError("bubblewrap cannot create the build sandbox as the operator inside this namespace: "
                            + out.strip() + "\nzornd has no unconfined fallback; see README.md (Prerequisites)")
        log("launcher", "bubblewrap build sandbox is functional for the operator")

    # --- the daemon ----------------------------------------------------------------------

    def start_daemon(self, initial):
        """Launches zornd with a NEW connected stream: a fresh daemon needs a fresh agent channel."""
        if self.daemon is not None:
            raise DemoError("stop the previous daemon before opening another channel")
        self.generation += 1
        ours, theirs = socket.socketpair(socket.AF_UNIX, socket.SOCK_STREAM)
        argv = [os.path.join(self.bin, "zornd"), "--cell", self.cell, "--store", self.store,
                "--runtime-dir", self.runtime, "--agent-fd", str(theirs.fileno())]
        if initial:
            argv += ["--initial", self.seed]
        log_path = os.path.join(self.logs, f"zornd-{self.generation}.log")
        log("launcher", "operator$ " + " ".join(argv).replace(self.work, "$WORK"))
        try:
            for attempt in range(50):
                with open(log_path, "ab") as err:
                    proc = self.spawn("operator", argv, pass_fd=theirs.fileno(), env=self.operator_env(),
                                      stdout=subprocess.PIPE, stderr=err)
                self.daemon = {"proc": proc, "agent_end": ours, "log": log_path, "pid": proc.pid}
                # Bootstrap builds the seed before the native host's 60 s readiness deadline.
                if not select.select([proc.stdout], [], [], self.ready_timeout)[0]:
                    raise DemoError(f"zornd did not become ready in {self.ready_timeout} seconds")
                line = proc.stdout.readline()
                if line:
                    break
                proc.stdout.close()
                proc.wait(timeout=5)
                with open(log_path) as f:
                    tail = f.read().strip().splitlines()
                error = tail[-1] if tail else ""
                if "E_STORE_LOCKED" in error and attempt < 49:
                    time.sleep(0.1)  # the previous host still holds the store; it exits without its supervisor
                    continue
                raise DemoError(f"zornd did not start (exit {proc.returncode}): {error}")
        finally:
            theirs.close()
            if self.daemon is None:
                ours.close()
        ready = json.loads(line)
        if ready.get("ready") is not True or ready.get("cell") != self.cell or ready.get("pid") != proc.pid:
            raise DemoError(f"unexpected ready line {ready}")
        log("launcher", "ready: " + json.dumps(ready).replace(self.work, "$WORK"))

    def stop_daemon(self, sig=signal.SIGTERM):
        d, self.daemon = self.daemon, None
        if d is None:
            return
        hosts = [pid for pid, (comm, _) in descendants(d["pid"]).items() if comm == "zorn-host"]
        timed_out = False
        try:
            if d["proc"].poll() is None:
                d["proc"].send_signal(sig)
            try:
                d["proc"].wait(timeout=20)
            except subprocess.TimeoutExpired:
                timed_out = True
                d["proc"].kill()
                d["proc"].wait()
            deadline = time.monotonic() + 20
            while any(not gone(pid) for pid in hosts):
                if time.monotonic() >= deadline:
                    raise DemoError("the managed host did not exit after zornd stopped")
                time.sleep(0.02)
            if timed_out:
                raise DemoError("zornd did not stop in 20 seconds and was killed")
        finally:
            d["agent_end"].close()
            d["proc"].stdout.close()

    # --- the demo ------------------------------------------------------------------------

    def proposal_id(self, out):
        ids = [l.split("=", 1)[1] for l in out.splitlines() if l.startswith("proposal_id=")]
        if len(ids) != 1:
            raise DemoError("the agent did not report one proposal ID")
        return ids[0]

    def crash_during_build(self):
        """Kills the daemon while it builds the agent's submission, so the agent's client sees
        an uncertain result (exit 3) for a request whose outcome it cannot know."""
        pid = self.daemon["pid"]
        agent = self.agent_step("uncertain", background=True)
        deadline = time.monotonic() + 60
        building = False
        while time.monotonic() < deadline and agent.poll() is None:
            if any(comm in ("bwrap", "zorn-build") for comm, _ in descendants(pid).values()):
                building = True
                break
            time.sleep(0.002)
        if building:
            log("launcher", "the daemon is building the agent's submission: SIGKILL zornd (simulated crash)")
            self.stop_daemon(signal.SIGKILL)
        out, _ = agent.communicate(timeout=60)
        log("agent", out)
        if agent.returncode != 0:
            raise DemoError(f"agent step uncertain failed with exit {agent.returncode}")
        if not building:
            log("launcher", "the build finished before the crash could be injected; stopping the daemon anyway")
            self.stop_daemon(signal.SIGKILL)

    def run_demo(self):
        banner("1. Operator provisions identities, quota-bounded store and trusted binaries")
        self.check_namespace()
        self.provision()
        self.probe_sandbox()
        log("launcher", f"store quota: tmpfs size={self.args.quota} at $WORK/operator/store (operator-only 0700)")

        banner("2. Operator bootstraps the cell; the agent receives only its connected stream")
        self.start_daemon(initial=True)
        self.agent_step("whoami")
        self.agent_step("isolation", os.path.join(self.runtime, "operator.sock"), self.store, str(self.daemon["pid"]))

        banner("3. Agent reads the live program, verifies and commits a live migration")
        self.agent_step("observe")
        self.agent_step("migrate")

        banner("4. Agent requests a new capability (clock); the operator reviews and denies it")
        clock = self.proposal_id(self.agent_step("request", "patch_clock.zorn"))
        self.operator_step("review", clock)
        self.operator_step("deny", clock)
        self.agent_step("receipt", clock, "denied")

        banner("5. Agent requests log; the operator independently approves this exact proposal")
        logp = self.proposal_id(self.agent_step("request", "patch_log.zorn"))
        self.operator_step("review", logp)
        self.operator_step("approve", logp)
        self.agent_step("receipt", logp, "committed")
        self.agent_step("scope")

        banner("6. Operator checkpoints and restarts the daemon; the agent gets a fresh channel")
        time.sleep(1)
        self.operator_step("checkpoint")
        time.sleep(1)  # ticks after the checkpoint are not durable
        self.agent_step("count")
        log("launcher", "operator stops zornd (SIGTERM); the old agent channel is closed")
        self.stop_daemon()
        self.start_daemon(initial=False)
        self.agent_step("restarted")

        banner("7. A lost reply: the daemon crashes mid-submit; the agent reconciles by receipt ID")
        self.crash_during_build()
        log("launcher", "operator provisions a fresh channel to the same managed store")
        self.start_daemon(initial=False)
        self.agent_step("restarted")
        self.agent_step("reconcile")

        banner("8. A parked fault: the agent commits a source repair; operator resume checks invariants")
        self.agent_step("fault")
        self.agent_step("repair")
        self.operator_step("resume")
        self.agent_step("count")

        banner("9. Daemon logs (operator-only); the log lines come from the approved log capability")
        self.dump_logs()
        banner("Demo complete")

    def dump_logs(self):
        if not self.generation or not os.path.isdir(self.logs):
            return
        for name in sorted(os.listdir(self.logs)):
            with open(os.path.join(self.logs, name), errors="backslashreplace", newline="") as f:
                for line in f:
                    log(name, line)

    def cleanup(self):
        try:
            self.stop_daemon()
        except Exception as e:  # never leave files behind because of a stop error
            log("launcher", f"stopping zornd: {e}")
        if self.mounted:
            subprocess.run(["/usr/bin/umount", self.store_fs], check=False)
        # run.sh owns the mktemp directory. Never recursively remove a caller's --work.


def main(demo_class=Demo):
    p = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    p.add_argument("--example", required=True)
    p.add_argument("--work", required=True)
    p.add_argument("--bin-dir", required=True)
    p.add_argument("--host", required=True)
    p.add_argument("--operator", required=True, help="UID:GID inside the namespace")
    p.add_argument("--agent", required=True, help="UID:GID inside the namespace")
    p.add_argument("--operator-home", required=True)
    p.add_argument("--quota", default="64m")
    args = p.parse_args()
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(130))
    demo = demo_class(args)
    try:
        demo.run_demo()
        return 0
    except (DemoError, subprocess.CalledProcessError, OSError) as e:
        print(f"[launcher] FAILED: {e}", file=sys.stderr, flush=True)
        demo.dump_logs()
        return 1
    except KeyboardInterrupt:
        print("[launcher] interrupted", file=sys.stderr, flush=True)
        return 130
    finally:
        demo.cleanup()


if __name__ == "__main__":
    sys.exit(main())
