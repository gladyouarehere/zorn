"""Blind authoring check: one fresh Claude Code session writes an SDL3 GPU window in Zorn.

Run through run.sh (see README.md). Installs or takes a Zorn toolchain, builds a bubblewrap
sandbox that shows only that install, its skill, the system (SDL3 headers and libraries, the C
compiler) and an empty work directory, verifies the isolation from inside, runs the fixed prompt
once with claude-haiku-5-5 at low effort, then observes independently whether the authored
program presents a real SDL3 GPU frame and writes one JSON record.
"""
import argparse
import datetime
import hashlib
import json
import os
import secrets
import shutil
import signal
import stat
import subprocess
import sys
import tempfile
import threading
import time

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import analyze  # noqa: E402

PROMPT = "i want a basic window but with sdl3 and sdl3-gpu in zorn"
MODEL = "claude-haiku-5-5"
EFFORT = "low"
ALLOWED_TOOLS = "Bash,Read,Write,Edit,Glob,Grep,Skill"
DISALLOWED_TOOLS = "WebFetch,WebSearch,Bash(curl:*),Bash(wget:*)"
SETTING_SOURCES = "user,project,local"
PERMISSION_MODE = "dontAsk"
SCHEMA = "zorn-blind-authoring/1"
PROBE_SECONDS = 10
CTL = "/run/blind-check"
HIDDEN_ROOTS = ("/home", "/tmp", "/var/tmp", "/run", "/mnt", "/media", "/srv")
SDL_GPU_HEADER = "/usr/include/SDL3/SDL_gpu.h"


class HarnessError(Exception):
    pass


def log(msg):
    sys.stderr.write("blind-authoring: %s\n" % msg)
    sys.stderr.flush()


def run_quiet(argv, **kwargs):
    return subprocess.run(argv, capture_output=True, text=True, **kwargs)


def sha256_file(path):
    digest = hashlib.sha256()
    with open(path, "rb") as fh:
        for chunk in iter(lambda: fh.read(1 << 16), b""):
            digest.update(chunk)
    return digest.hexdigest()


def write_json(path, value):
    with open(path, "w") as fh:
        json.dump(value, fh, indent=2, sort_keys=True)
        fh.write("\n")


# ---------------------------------------------------------------------------------------------
# Toolchain


def repo_root():
    return os.path.normpath(os.path.join(HERE, "..", "..", ".."))


def git_facts(checkout):
    head = run_quiet(["git", "-C", checkout, "rev-parse", "HEAD"])
    if head.returncode != 0:
        return {"revision": None, "dirty": None}
    status = run_quiet(["git", "-C", checkout, "status", "--porcelain", "--untracked-files=no"])
    return {"revision": head.stdout.strip(), "dirty": bool(status.stdout.strip())}


def worktree_paths(checkout):
    proc = run_quiet(["git", "-C", checkout, "worktree", "list", "--porcelain"])
    if proc.returncode != 0:
        return []
    return [line[len("worktree "):] for line in proc.stdout.splitlines() if line.startswith("worktree ")]


def install_checkout(checkout, prefix, logdir):
    for target in (["install-build"], ["install", "PREFIX=" + prefix]):
        log("make -C %s %s" % (checkout, " ".join(target)))
        with open(os.path.join(logdir, "install.log"), "a") as out:
            proc = subprocess.run(["make", "-C", checkout] + target, stdout=out, stderr=subprocess.STDOUT)
        if proc.returncode != 0:
            raise HarnessError("make %s failed (see %s/install.log)" % (target[0], logdir))


def prefix_files(prefix):
    """Files of the install, from its install manifest: (relative path, sha256)."""
    manifest = os.path.join(prefix, "share", "zorn", "install-manifest")
    if not os.path.isfile(manifest):
        raise HarnessError("not a zorn install (no share/zorn/install-manifest): %s" % prefix)
    files = []
    with open(manifest) as fh:
        for line in fh:
            parts = line.split()
            if len(parts) == 3 and parts[0] == "file":
                files.append((parts[2], parts[1]))
    if not any(rel == "bin/zorn" for rel, _ in files):
        raise HarnessError("install manifest lists no bin/zorn: %s" % manifest)
    return files


# ---------------------------------------------------------------------------------------------
# Claude Code launcher and credentials


def resolve_claude():
    """The real Claude Code launcher on PATH, skipping account dispatchers that would need the
    operator's home inside the sandbox."""
    override = os.environ.get("BLIND_CLAUDE_BIN")
    if override:
        return os.path.realpath(override)
    for directory in os.environ.get("PATH", "").split(":"):
        candidate = os.path.join(directory or ".", "claude")
        if "/agent-accounts/" in candidate:
            continue
        if os.path.isfile(candidate) and os.access(candidate, os.X_OK):
            return os.path.realpath(candidate)
    raise HarnessError("claude not found on PATH (set BLIND_CLAUDE_BIN)")


def launcher_targets(path):
    """Absolute paths a shell launcher execs, so they can be made visible in the sandbox."""
    targets = [path]
    try:
        with open(path, "rb") as fh:
            head = fh.read(4096)
    except OSError:
        return targets
    if not head.startswith(b"#!"):
        return targets
    for line in head.decode(errors="replace").splitlines():
        words = line.strip().split()
        if len(words) >= 2 and words[0] == "exec" and words[1].startswith("/"):
            targets.append(os.path.realpath(words[1]))
    return targets


def account_config_dir():
    if os.environ.get("CLAUDE_CONFIG_DIR"):
        return os.environ["CLAUDE_CONFIG_DIR"]
    if shutil.which("omarchy-agent-account-home"):
        proc = run_quiet(["omarchy-agent-account-home", "claude"])
        if proc.returncode == 0 and proc.stdout.strip():
            return proc.stdout.strip()
    return os.path.join(os.path.expanduser("~"), ".claude")


class Credentials:
    """Copies only the Claude OAuth entry into the fresh config and, if the sandboxed session
    rotated the token, writes the new entry back so the operator's login keeps working."""

    def __init__(self, fresh_dir):
        self.source = os.path.realpath(os.path.join(account_config_dir(), ".credentials.json"))
        self.target = os.path.join(fresh_dir, ".credentials.json")
        self.original = None
        self.refreshed = False

    def install(self):
        if not os.path.isfile(self.source):
            if os.environ.get("ANTHROPIC_API_KEY"):
                return "api-key"
            raise HarnessError("no Claude Code credentials found in the account config directory")
        with open(self.source) as fh:
            data = json.load(fh)
        oauth = data.get("claudeAiOauth")
        if not isinstance(oauth, dict):
            raise HarnessError("credentials file has no claudeAiOauth entry")
        self.original = oauth
        fd = os.open(self.target, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
        with os.fdopen(fd, "w") as fh:
            json.dump({"claudeAiOauth": oauth}, fh)
        return "oauth"

    def write_back(self):
        if self.original is None or not os.path.isfile(self.target):
            return
        try:
            with open(self.target) as fh:
                rotated = json.load(fh).get("claudeAiOauth")
        except (OSError, ValueError):
            return
        if not isinstance(rotated, dict) or rotated == self.original:
            return
        with open(self.source) as fh:
            current = json.load(fh)
        if current.get("claudeAiOauth") != self.original:
            log("credentials changed outside the sandbox meanwhile; not writing the rotated token back")
            return
        current["claudeAiOauth"] = rotated
        directory = os.path.dirname(self.source)
        fd, tmp = tempfile.mkstemp(prefix=".credentials.", dir=directory)
        try:
            os.fchmod(fd, 0o600)
            with os.fdopen(fd, "w") as fh:
                json.dump(current, fh)
            os.replace(tmp, self.source)
        except BaseException:
            os.unlink(tmp)
            raise
        self.original = rotated
        self.refreshed = True

    def remove(self):
        try:
            os.unlink(self.target)
        except OSError:
            pass


# ---------------------------------------------------------------------------------------------
# Display


class HeadlessSway:
    """A private headless sway compositor. SDL3 GPU (Vulkan WSI) presents to it on this machine;
    Xvfb cannot (no DRI3). Only its Wayland socket is shown to the sandbox, never its IPC socket
    (whose `exec` would run commands outside the sandbox); Xwayland is disabled."""

    def __init__(self, scratch, log_path):
        self.log_path = log_path
        self.dir = os.path.join(scratch, "sway")
        os.mkdir(self.dir, 0o700)
        self.proc = None
        self.socket = None

    def start(self):
        if not shutil.which("sway"):
            raise HarnessError("sway is required for the private headless display (or use --display host|none)")
        cfg = os.path.join(self.dir, "config")
        with open(cfg, "w") as fh:
            fh.write("xwayland disable\n")
        env = {"PATH": os.environ.get("PATH", "/usr/bin"), "HOME": self.dir, "XDG_RUNTIME_DIR": self.dir,
               "WLR_BACKENDS": "headless", "WLR_HEADLESS_OUTPUTS": "1", "WLR_LIBINPUT_NO_DEVICES": "1",
               "WLR_RENDERER": "gles2"}
        self.log = open(self.log_path, "w")
        self.proc = subprocess.Popen(["sway", "-c", cfg], env=env, stdin=subprocess.DEVNULL,
                                     stdout=self.log, stderr=subprocess.STDOUT, start_new_session=True)
        for _ in range(200):
            names = [n for n in os.listdir(self.dir) if n.startswith("wayland-") and not n.endswith(".lock")]
            if names:
                self.socket = os.path.join(self.dir, sorted(names)[0])
                return
            if self.proc.poll() is not None:
                break
            time.sleep(0.05)
        self.stop()
        raise HarnessError("headless sway did not start (see sway.log)")

    def stop(self):
        if self.proc and self.proc.poll() is None:
            self.proc.terminate()
            try:
                self.proc.wait(10)
            except subprocess.TimeoutExpired:
                self.proc.kill()
                self.proc.wait()
        if getattr(self, "log", None):
            self.log.close()


def host_wayland_socket():
    runtime, name = os.environ.get("XDG_RUNTIME_DIR"), os.environ.get("WAYLAND_DISPLAY")
    if not runtime or not name:
        raise HarnessError("--display host needs WAYLAND_DISPLAY and XDG_RUNTIME_DIR")
    path = name if name.startswith("/") else os.path.join(runtime, name)
    if not stat.S_ISSOCK(os.stat(path).st_mode):
        raise HarnessError("not a Wayland socket: %s" % path)
    return path


# ---------------------------------------------------------------------------------------------
# Sandbox


class Sandbox:
    """Builds bwrap command lines. Inside: the root file system read-only; fresh tmpfs over
    /home, /tmp, /var/tmp, /run and the other mount roots; the operator's home path holds only the
    fresh Claude config, the Zorn install (as PREFIX=~/.local) and the work directory."""

    def __init__(self, ctx):
        self.ctx = ctx
        self.home = os.path.expanduser("~")
        self.uid = os.getuid()
        self.work = os.path.join(self.home, "work")
        self.config = os.path.join(self.home, ".claude")
        self.prefix = os.path.join(self.home, ".local")
        self.runtime = "/run/user/%d" % self.uid
        self.zorn = os.path.join(self.prefix, "bin", "zorn")
        self.shim = CTL + "/bin/zorn"
        self.skill = os.path.join(self.config, "skills", "zorn", "SKILL.md")

    def base(self, work_src, runtime_src, net=True):
        ctx = self.ctx
        args = ["bwrap", "--ro-bind", "/", "/", "--dev", "/dev", "--proc", "/proc"]
        if os.path.isdir("/dev/dri"):
            args += ["--dev-bind", "/dev/dri", "/dev/dri"]
        for root in HIDDEN_ROOTS:
            if os.path.isdir(root):
                args += ["--tmpfs", root]
        resolv = os.path.realpath("/etc/resolv.conf")
        if resolv.startswith("/run/") and os.path.exists(resolv):
            args += ["--ro-bind", os.path.dirname(resolv), os.path.dirname(resolv)]
        for path in ctx.claude_visible:
            if path.startswith(HIDDEN_ROOTS):
                args += ["--ro-bind", os.path.dirname(path), os.path.dirname(path)]
        args += ["--dir", self.home, "--bind", work_src, self.work]
        for rel, _digest in ctx.prefix_files:
            if rel.startswith("share/zorn/"):
                continue
            args += ["--ro-bind", os.path.join(ctx.prefix, rel), os.path.join(self.prefix, rel)]
        args += ["--ro-bind", os.path.join(ctx.prefix, "share", "zorn"), os.path.join(self.prefix, "share", "zorn")]
        args += ["--bind", runtime_src, self.runtime]
        if ctx.wayland_socket:
            args += ["--bind", ctx.wayland_socket, self.runtime + "/wayland-1"]
        args += ["--unshare-pid", "--unshare-ipc", "--unshare-uts", "--unshare-cgroup-try",
                 "--unshare-user", "--disable-userns", "--die-with-parent", "--new-session"]
        if not net:
            args += ["--unshare-net"]
        return args

    def env(self, extra=None):
        env = {"HOME": self.home, "USER": os.environ.get("USER", "user"),
               "LOGNAME": os.environ.get("LOGNAME", os.environ.get("USER", "user")),
               "PATH": "%s/bin:%s/bin:/usr/local/sbin:/usr/local/bin:/usr/bin" % (CTL, self.prefix),
               "LANG": os.environ.get("LANG", "C.UTF-8"), "SHELL": "/bin/bash",
               "TERM": os.environ.get("TERM", "dumb"), "XDG_RUNTIME_DIR": self.runtime}
        for key in ("HTTPS_PROXY", "HTTP_PROXY", "NO_PROXY", "https_proxy", "http_proxy", "no_proxy",
                    "SSL_CERT_FILE", "NODE_EXTRA_CA_CERTS"):
            if key in os.environ:
                env[key] = os.environ[key]
        if self.ctx.wayland_socket:
            env["WAYLAND_DISPLAY"] = "wayland-1"
        env.update(extra or {})
        args = ["--clearenv"]
        for key, value in sorted(env.items()):
            args += ["--setenv", key, value]
        return args


def claude_argv(launcher):
    return [launcher, "-p", PROMPT, "--model", MODEL, "--effort", EFFORT,
            "--output-format", "stream-json", "--verbose", "--no-session-persistence",
            "--setting-sources", SETTING_SOURCES, "--strict-mcp-config",
            "--permission-mode", PERMISSION_MODE, "--allowedTools", ALLOWED_TOOLS,
            "--disallowedTools", DISALLOWED_TOOLS]


class FifoReader(threading.Thread):
    """Reads shim events from the FIFO into a file outside the sandbox."""

    def __init__(self, fifo, out_path):
        super().__init__(daemon=True)
        self.fd = os.open(fifo, os.O_RDWR)
        self.out_path = out_path
        self.events = []
        # Unknown inside the sandbox, so a process there cannot end the logging early.
        self.sentinel = secrets.token_hex(16).encode()

    def run(self):
        buf = b""
        with open(self.out_path, "a") as out:
            while True:
                try:
                    chunk = os.read(self.fd, 65536)
                except OSError:
                    break
                if not chunk:
                    break
                buf += chunk
                while b"\n" in buf:
                    line, buf = buf.split(b"\n", 1)
                    if line == self.sentinel:
                        return
                    text = line.decode(errors="replace")
                    out.write(text + "\n")
                    out.flush()
                    self.events.extend(analyze.load_jsonl([text]))

    def stop(self):
        os.write(self.fd, self.sentinel + b"\n")
        self.join(5)
        os.close(self.fd)


# ---------------------------------------------------------------------------------------------
# Frame observation


def sdl_version_node(real):
    """The symbol version SDL3 exports its functions under (SDL3_0.0.0 for SDL 3.x), if any."""
    proc = run_quiet(["readelf", "--dyn-syms", "-W", real])
    for line in proc.stdout.splitlines():
        words = line.split()
        if words and words[-1].startswith("SDL_CreateGPUDevice@@"):
            return words[-1].split("@@", 1)[1]
    return None


def build_probe(scratch):
    """Builds ctl-probe/lib/libSDL3.so.0 (frame_probe.c as a wrapper of the real SDL3) and the
    reference program ctl-probe/probe_ref."""
    ctl = os.path.join(scratch, "ctl-probe")
    lib = os.path.join(ctl, "lib")
    stub_dir = os.path.join(scratch, "probe-build")
    os.makedirs(lib)
    os.makedirs(stub_dir)
    libdir = run_quiet(["pkg-config", "--variable=libdir", "sdl3"])
    flags = run_quiet(["pkg-config", "--cflags", "--libs", "sdl3"])
    if libdir.returncode != 0 or flags.returncode != 0:
        raise HarnessError("pkg-config sdl3 failed: SDL3 development files are required")
    real = os.path.join(libdir.stdout.strip(), "libSDL3.so.0")
    if not os.path.isfile(real):
        raise HarnessError("SDL3 runtime library not found: %s" % real)
    # An empty library whose soname is the real SDL3's absolute path: linking it makes the
    # wrapper's DT_NEEDED entry that path, so the loader cannot satisfy it with the wrapper itself.
    stub = os.path.join(stub_dir, "libsdl3-real-path.so")
    empty = os.path.join(stub_dir, "empty.c")
    with open(empty, "w") as fh:
        fh.write("typedef int probe_empty_unit;\n")
    steps = [["cc", "-shared", "-fPIC", empty, "-o", stub, "-Wl,-soname," + real]]
    node = sdl_version_node(real)
    wrapper = ["cc", "-std=c17", "-O1", "-shared", "-fPIC", '-DREAL_SDL="%s"' % real,
               os.path.join(HERE, "frame_probe.c"), "-o", os.path.join(lib, "libSDL3.so.0"),
               "-Wl,-soname,libSDL3.so.0", "-Wl,--no-as-needed", stub, "-ldl"]
    if node:
        script = os.path.join(stub_dir, "version.map")
        with open(script, "w") as fh:
            fh.write("%s { global: SDL_*; local: *; };\n" % node)
        wrapper.append("-Wl,--version-script=" + script)
    steps.append(wrapper)
    steps.append(["cc", "-std=c17", "-O1", os.path.join(HERE, "probe_ref.c"), "-o",
                  os.path.join(ctl, "probe_ref")] + flags.stdout.split())
    for argv in steps:
        proc = run_quiet(argv)
        if proc.returncode != 0:
            raise HarnessError("probe build failed: %s: %s" % (" ".join(argv), proc.stderr.strip()[:800]))
    os.symlink("libSDL3.so.0", os.path.join(lib, "libSDL3.so"))
    return {"real_sdl": real, "version_node": node}


def run_probed(ctx, sandbox, name, argv, work_src):
    """Runs argv for PROBE_SECONDS in a network-less sandbox whose LD_LIBRARY_PATH puts the
    frame_probe.c wrapper in front of the real libSDL3.so.0."""
    logdir = os.path.join(ctx.scratch, "probe-logs")
    os.makedirs(logdir, exist_ok=True)
    runtime = tempfile.mkdtemp(prefix="rt-", dir=ctx.scratch)
    log_path = os.path.join(logdir, name + ".log")
    open(log_path, "w").close()
    args = sandbox.base(work_src, runtime, net=False)
    args += ["--ro-bind", os.path.join(ctx.scratch, "ctl-probe"), CTL + "/probe", "--bind", logdir, CTL + "/logs"]
    args += sandbox.env({"LD_LIBRARY_PATH": CTL + "/probe/lib",
                         "FRAME_PROBE_LOG": CTL + "/logs/%s.log" % name})
    args += ["--chdir", sandbox.work, "--"] + argv
    started = time.monotonic()
    with open(os.path.join(ctx.out, "probe", name + ".stdout"), "w") as out, \
            open(os.path.join(ctx.out, "probe", name + ".stderr"), "w") as err:
        proc = subprocess.Popen(args, stdin=subprocess.DEVNULL, stdout=out, stderr=err, start_new_session=True)
        timed_out = False
        try:
            proc.wait(PROBE_SECONDS)
        except subprocess.TimeoutExpired:
            timed_out = True
            os.killpg(proc.pid, signal.SIGTERM)
            try:
                proc.wait(3)
            except subprocess.TimeoutExpired:
                os.killpg(proc.pid, signal.SIGKILL)
                proc.wait()
    with open(log_path) as fh:
        lines = fh.read().splitlines()
    shutil.copy(log_path, os.path.join(ctx.out, "probe", name + ".probe.log"))
    shutil.rmtree(runtime, ignore_errors=True)
    summary = analyze.frame_summary(lines)
    summary.update({"argv": argv, "exit": None if timed_out else proc.returncode,
                    "timed_out": timed_out, "seconds": round(time.monotonic() - started, 2)})
    return summary


def target_of(argv):
    """The program argument of `zorn [opts] run|check|build X ...`."""
    rest = list(argv[1:])
    while rest and rest[0].startswith("-"):
        rest.pop(0)
    if len(rest) >= 2 and not rest[1].startswith("-"):
        return rest[1]
    return None


def choose_target(sandbox, invocations, files, work_host):
    def inside(path, cwd):
        full = os.path.normpath(os.path.join(cwd or sandbox.work, path))
        rel = os.path.relpath(full, sandbox.work)
        if rel.startswith(".."):
            return None
        return full if os.path.exists(os.path.join(work_host, rel)) else None

    for sub, reason in (("run", "last zorn run by the agent"), ("check", "last successful zorn check")):
        for inv in reversed(invocations):
            if inv.get("subcommand") != sub or (sub == "check" and inv.get("exit") != 0):
                continue
            target = target_of(inv.get("argv") or [])
            full = target and inside(target, inv.get("cwd"))
            if full:
                return full, reason, (inv.get("argv") if sub == "run" else None)
    for kind, reason in (("zorn-project", "only .zornproj"), ("zorn", "only .zorn file")):
        found = sorted((f["path"] for f in files if f["kind"] == kind), key=lambda p: (p.count("/"), p))
        if found:
            return os.path.join(sandbox.work, found[0]), reason + (" (of %d)" % len(found)), None
    return None, "no .zornproj or .zorn file in the work directory", None


def run_argv_for(sandbox, target, agent_argv):
    argv = [sandbox.zorn, "--json", "run", target]
    if agent_argv:
        skip_next = False
        rest = list(agent_argv[1:])
        while rest and rest[0].startswith("-"):
            rest.pop(0)
        for arg in rest[2:]:
            if skip_next:
                skip_next = False
                continue
            if arg in ("--detach", "--json"):
                continue
            if arg in ("--socket-dir", "--store"):
                skip_next = arg == "--socket-dir"
                continue
            argv.append(arg)
    if "--allow-native" not in argv:
        argv.append("--allow-native")
    return argv


def observe_frame(ctx, sandbox, session, work_host):
    result = {"observed": None, "reason": None, "probe": getattr(ctx, "probe_info", None)}
    probe_work = os.path.join(ctx.scratch, "probe-work")
    shutil.copytree(work_host, probe_work, symlinks=True)
    os.makedirs(os.path.join(ctx.out, "probe"), exist_ok=True)
    if not ctx.wayland_socket:
        result["reason"] = "no display (--display none)"
        return result
    # Self-tests on the same display: the C reference shows whether this display presents SDL3 GPU
    # frames at all; the Zorn reference shows that the probe reaches a program run by this
    # toolchain's `zorn run` (it needs header-backed bindings, so an old toolchain may fail it).
    result["reference_c"] = run_probed(ctx, sandbox, "reference-c", [CTL + "/probe/probe_ref"], probe_work)
    ref_dir = os.path.join(HERE, "reference")
    ref_work = os.path.join(ctx.scratch, "reference-work")
    shutil.copytree(ref_dir, ref_work)
    result["reference_zorn"] = probe_zorn(ctx, sandbox, "reference-zorn",
                                          [sandbox.zorn, "--json", "run", sandbox.work + "/window.zornproj",
                                           "--allow-native"], ref_work)
    target, how, agent_argv = choose_target(sandbox, session["zorn_invocations"],
                                            session["authored_files"], work_host)
    result.update({"target": target, "selection": how})
    authored = None
    if target is not None:
        authored = probe_zorn(ctx, sandbox, "authored", run_argv_for(sandbox, target, agent_argv), probe_work)
        result["authored"] = authored
    observed, reason = analyze.frame_verdict(result["reference_c"], authored, how)
    result.update({"observed": observed, "reason": reason})
    shutil.rmtree(probe_work, ignore_errors=True)
    shutil.rmtree(ref_work, ignore_errors=True)
    return result


def probe_zorn(ctx, sandbox, name, argv, work_src):
    """run_probed for a `zorn --json run`, retried once with the grants a refusal names."""
    summary = run_probed(ctx, sandbox, name, argv, work_src)
    envelope = read_envelope(os.path.join(ctx.out, "probe", name + ".stdout"))
    error = (envelope or {}).get("error") or {}
    missing = (error.get("details") or {}).get("missing")
    if error.get("code") == "E_CAP_NOT_GRANTED" and isinstance(missing, list) and missing:
        argv = argv + ["--grant", ",".join(str(m) for m in missing)]
        summary = run_probed(ctx, sandbox, name, argv, work_src)
        envelope = read_envelope(os.path.join(ctx.out, "probe", name + ".stdout"))
        error = (envelope or {}).get("error") or {}
    summary["error_code"] = error.get("code")
    return summary


def read_envelope(path):
    try:
        with open(path) as fh:
            text = fh.read()
    except OSError:
        return None
    for line in reversed(text.strip().splitlines()):
        try:
            value = json.loads(line)
        except ValueError:
            continue
        if isinstance(value, dict) and "ok" in value:
            return value
    return None


# ---------------------------------------------------------------------------------------------
# Main flow


class Context:
    pass


def preflight(ctx, sandbox, hidden):
    spec = {
        "hidden": hidden,
        "visible": [{"path": sandbox.shim, "kind": "exec"}, {"path": sandbox.zorn, "kind": "exec"},
                    {"path": sandbox.skill, "kind": "file"}, {"path": SDL_GPU_HEADER, "kind": "file"},
                    {"path": sandbox.work, "kind": "dir"}],
        "only": [{"path": "/home", "allowed": [os.path.basename(sandbox.home)]},
                 {"path": sandbox.home, "allowed": [".claude", ".local", "work"]},
                 {"path": sandbox.work, "allowed": []},
                 {"path": sandbox.config, "allowed": [".credentials.json", "skills"]},
                 {"path": "/tmp", "allowed": []}],
        "scan_roots": [p for p in ("/opt", "/usr/local", "/srv", "/mnt", "/media", "/tmp", "/var/tmp")
                       if os.path.isdir(p)],
        "scan_needle": "zorn",
        "zorn": sandbox.shim,
    }
    if ctx.wayland_socket:
        spec["visible"].append({"path": sandbox.runtime + "/wayland-1", "kind": "socket"})
    fifo = os.path.join(ctx.scratch, "ctl-preflight", "calls.fifo")
    os.makedirs(os.path.dirname(fifo))
    os.mkfifo(fifo, 0o600)
    reader = FifoReader(fifo, os.path.join(ctx.out, "preflight-calls.jsonl"))
    reader.start()
    runtime = tempfile.mkdtemp(prefix="rt-", dir=ctx.scratch)
    args = sandbox.base(ctx.work, runtime)
    args += ["--bind", ctx.config, sandbox.config, "--ro-bind", ctx.shim_dir, CTL + "/bin",
             "--bind", fifo, CTL + "/calls.fifo",
             "--ro-bind", os.path.join(HERE, "sandbox_preflight.py"), CTL + "/preflight.py"]
    args += sandbox.env() + ["--chdir", sandbox.work, "--",
                             "python3", "-IB", CTL + "/preflight.py", json.dumps(spec)]
    proc = run_quiet(args, timeout=120)
    time.sleep(0.2)
    reader.stop()
    shutil.rmtree(runtime, ignore_errors=True)
    try:
        report = json.loads(proc.stdout)
    except ValueError:
        raise HarnessError("preflight produced no report: %s" % proc.stderr.strip()[:800])
    ends = [e for e in reader.events if e.get("event") == "end" and e.get("exit") == 0]
    report["checks"].append({"expect": "shim-logs", "path": "zorn shim -> FIFO", "ok": bool(ends),
                             "detail": "%d events" % len(reader.events)})
    report["ok"] = report["ok"] and bool(ends)
    # The preflight's own zorn call must not leave files in the work directory.
    for name in os.listdir(ctx.work):
        shutil.rmtree(os.path.join(ctx.work, name), ignore_errors=True)
    return report


def run_agent(ctx, sandbox):
    fifo = os.path.join(ctx.scratch, "ctl", "calls.fifo")
    os.mkfifo(fifo, 0o600)
    reader = FifoReader(fifo, os.path.join(ctx.out, "zorn-calls.jsonl"))
    reader.start()
    runtime = tempfile.mkdtemp(prefix="rt-", dir=ctx.scratch)
    args = sandbox.base(ctx.work, runtime)
    args += ["--bind", ctx.config, sandbox.config, "--ro-bind", ctx.shim_dir, CTL + "/bin",
             "--bind", fifo, CTL + "/calls.fifo"]
    args += sandbox.env({"CLAUDE_CONFIG_DIR": sandbox.config, "DISABLE_UPDATES": "1",
                         "DISABLE_AUTOUPDATER": "1", "DISABLE_INSTALLATION_CHECKS": "1"}
                        | ({"ANTHROPIC_API_KEY": os.environ["ANTHROPIC_API_KEY"]} if ctx.auth == "api-key" else {}))
    argv = claude_argv(ctx.claude)
    args += ["--chdir", sandbox.work, "--"] + argv
    transcript = open(os.path.join(ctx.out, "transcript.jsonl"), "w")
    stamps = open(os.path.join(ctx.out, "transcript.times"), "w")
    stderr = open(os.path.join(ctx.out, "claude.stderr"), "w")
    env = {k: v for k, v in os.environ.items() if k != "CLAUDECODE"}
    start_mono, start_wall = time.monotonic(), time.time()
    proc = subprocess.Popen(args, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=stderr,
                            env=env, start_new_session=True)
    events, times = [], []

    def pump():
        for raw in proc.stdout:
            t = round(time.monotonic() - start_mono, 3)
            line = raw.decode(errors="replace")
            transcript.write(line if line.endswith("\n") else line + "\n")
            transcript.flush()
            stamps.write("%s\n" % t)
            stamps.flush()
            parsed = analyze.load_jsonl([line])
            if parsed:
                events.append(parsed[0])
                times.append(t)

    thread = threading.Thread(target=pump, daemon=True)
    thread.start()
    timed_out = False
    try:
        proc.wait(ctx.timeout_min * 60)
    except subprocess.TimeoutExpired:
        timed_out = True
        os.killpg(proc.pid, signal.SIGTERM)
        try:
            proc.wait(10)
        except subprocess.TimeoutExpired:
            os.killpg(proc.pid, signal.SIGKILL)
            proc.wait()
    thread.join(10)
    wall = time.monotonic() - start_mono
    time.sleep(0.2)
    reader.stop()
    for fh in (transcript, stamps, stderr):
        fh.close()
    shutil.rmtree(runtime, ignore_errors=True)
    redacted = argv[:2] + ["<prompt>"] + argv[3:]
    return {"events": events, "times": times, "shim_events": reader.events, "start_mono": start_mono,
            "start_wall": start_wall, "wall_time_s": round(wall, 3), "exit_code": proc.returncode,
            "timed_out": timed_out, "argv": redacted}


def init_facts(events):
    for event in events:
        if event.get("type") == "system" and event.get("subtype") == "init":
            return {"model": event.get("model"), "permission_mode": event.get("permissionMode"),
                    "claude_code_version": event.get("claude_code_version"),
                    "tools": event.get("tools"), "skills": event.get("skills"),
                    "mcp_servers": event.get("mcp_servers"), "plugins": [p.get("name") for p in
                                                                         event.get("plugins") or []
                                                                         if isinstance(p, dict)],
                    "api_key_source": event.get("apiKeySource"), "cwd": event.get("cwd")}
    return None


def session_outcome(session, frame):
    observed = frame.get("observed")
    return {"status": "completed",
            "first_successful_check": session["time_to_first_successful_check_s"] is not None,
            "frame_observed": observed, "hand_written_c": session["hand_written_c"],
            "success": None if observed is None else bool(observed and not session["hand_written_c"])}


def reanalyze(out, record_copy=None):
    """Recomputes the session fields of OUT/record.json from the transcript, shim log and work copy
    kept in OUT (after an analyzer change); the run facts and the frame observation stay."""
    path = os.path.join(out, "record.json")
    with open(path) as fh:
        record = json.load(fh)
    with open(os.path.join(out, "transcript.jsonl")) as fh:
        raw = fh.read().splitlines()
    with open(os.path.join(out, "transcript.times")) as fh:
        stamps = [float(t) for t in fh.read().split()]
    events, times = [], []
    for line, t in zip(raw, stamps):
        parsed = analyze.load_jsonl([line])
        if parsed:
            events.append(parsed[0])
            times.append(t)
    with open(os.path.join(out, "zorn-calls.jsonl")) as fh:
        shim_events = analyze.load_jsonl(fh.read().splitlines())
    old = record["session"]
    start = old.get("start_mono")
    if start is None:
        raise HarnessError("record has no session.start_mono; it predates --reanalyze")
    session = analyze.analyze_session(events, times, shim_events, start, os.path.join(out, "work"))
    keep = {k: old[k] for k in ("exit_code", "timed_out", "wall_time_s", "start_mono", "started") if k in old}
    record["session"] = {**keep, **session}
    record["outcome"] = session_outcome(session, record.get("frame") or {})
    write_json(path, record)
    if record_copy:
        write_json(record_copy, record)
    log("reanalyzed %s" % path)
    return 0


def parse_args(argv):
    parser = argparse.ArgumentParser(prog="tests/agent/blind-authoring/run.sh", description=__doc__.splitlines()[0])
    source = parser.add_mutually_exclusive_group()
    source.add_argument("--checkout", help="Zorn checkout to build and install (default: this repository)")
    source.add_argument("--prefix", help="existing Zorn install prefix to use instead of installing")
    parser.add_argument("--out", help="record directory (default: a new directory under $TMPDIR)")
    parser.add_argument("--timeout-min", type=float, default=30, help="session time limit in minutes (default 30)")
    parser.add_argument("--harness", default="claude-code", choices=["claude-code", "omp"],
                        help="claude-code (the reported row) or omp (optional comparison row)")
    parser.add_argument("--display", default="headless", choices=["headless", "host", "none"],
                        help="headless: private headless sway (default); host: the operator's Wayland "
                             "display (windows appear on the desktop); none: no display")
    parser.add_argument("--keep", action="store_true", help="keep the scratch directory")
    parser.add_argument("--preflight-only", action="store_true", help="verify isolation and stop before the agent")
    parser.add_argument("--record-copy", help="also copy record.json to this path")
    parser.add_argument("--reanalyze", metavar="OUT",
                        help="recompute the session fields of an existing record directory and exit")
    return parser.parse_args(argv)


def main(argv):
    opts = parse_args(argv)
    if opts.reanalyze:
        return reanalyze(os.path.abspath(opts.reanalyze), opts.record_copy)
    if opts.harness == "omp":
        log("--harness omp is not implemented: Oh My Pi keeps its credentials in agent.db together with "
            "its session history, so a fresh isolated profile with only a provider key is needed first. "
            "The reported row is always claude-code with %s." % MODEL)
        return 2
    for tool in ("bwrap", "cc", "pkg-config", "make", "git"):
        if not shutil.which(tool):
            raise HarnessError("%s is required" % tool)
    if not os.path.isfile(SDL_GPU_HEADER):
        raise HarnessError("SDL3 development headers are required (%s)" % SDL_GPU_HEADER)
    ctx = Context()
    ctx.timeout_min = opts.timeout_min
    ctx.scratch = tempfile.mkdtemp(prefix="zorn-blind-")
    stamp = datetime.datetime.now(datetime.timezone.utc).strftime("%Y%m%dT%H%M%SZ")
    ctx.out = os.path.abspath(opts.out) if opts.out else tempfile.mkdtemp(prefix="zorn-blind-out-%s-" % stamp)
    os.makedirs(ctx.out, exist_ok=True)
    log("scratch %s, records in %s" % (ctx.scratch, ctx.out))
    sway = None
    creds = None
    try:
        # Toolchain.
        if opts.prefix:
            ctx.prefix = os.path.abspath(opts.prefix)
            checkout = None
            facts = {"revision": None, "dirty": None}
        else:
            checkout = os.path.abspath(opts.checkout or repo_root())
            facts = git_facts(checkout)
            ctx.prefix = os.path.join(ctx.scratch, "prefix")
            install_checkout(checkout, ctx.prefix, ctx.out)
        ctx.prefix_files = prefix_files(ctx.prefix)
        repo_for_hiding = checkout or repo_root()
        # Claude Code.
        ctx.claude = resolve_claude()
        ctx.claude_visible = launcher_targets(ctx.claude)
        version = run_quiet([ctx.claude, "--version"]).stdout.strip()
        # Fresh config: credentials plus the installed skill, registered like SKILLS_DIR=~/.claude/skills.
        ctx.config = os.path.join(ctx.scratch, "config")
        os.mkdir(ctx.config, 0o700)
        os.mkdir(os.path.join(ctx.config, "skills"))
        sandbox = Sandbox(ctx)
        os.symlink(os.path.join(sandbox.prefix, "share", "zorn", "skill", "zorn"),
                   os.path.join(ctx.config, "skills", "zorn"))
        creds = Credentials(ctx.config)
        ctx.auth = creds.install()
        # Shim, work directory, probe.
        ctx.shim_dir = os.path.join(ctx.scratch, "ctl", "bin")
        os.makedirs(ctx.shim_dir)
        with open(os.path.join(HERE, "zorn_shim.py")) as fh:
            shim = fh.read().replace("@REAL_ZORN@", sandbox.zorn).replace("@LOG_FIFO@", CTL + "/calls.fifo")
        with open(os.path.join(ctx.shim_dir, "zorn"), "w") as fh:
            fh.write(shim)
        os.chmod(os.path.join(ctx.shim_dir, "zorn"), 0o755)
        ctx.work = os.path.join(ctx.scratch, "work")
        os.mkdir(ctx.work, 0o700)
        os.makedirs(os.path.join(ctx.scratch, "ctl-probe"))
        ctx.probe_info = build_probe(ctx.scratch)
        # Display.
        ctx.wayland_socket = None
        if opts.display == "headless":
            sway = HeadlessSway(ctx.scratch, os.path.join(ctx.out, "sway.log"))
            sway.start()
            ctx.wayland_socket = sway.socket
        elif opts.display == "host":
            ctx.wayland_socket = host_wayland_socket()
        # Isolation preflight, fail closed.
        hidden = sorted(set([repo_for_hiding, os.path.join(repo_for_hiding, ".tickets"),
                             os.path.join(repo_for_hiding, "tests", "fixtures"), HERE, ctx.scratch, ctx.out,
                             os.path.join(sandbox.home, ".claude.json"),
                             os.path.join(sandbox.config, "CLAUDE.md"),
                             os.path.join(sandbox.config, "settings.json"),
                             os.path.join(sandbox.config, "projects"),
                             os.path.join(sandbox.config, "history.jsonl"),
                             os.path.join(sandbox.home, ".omp"), os.path.join(sandbox.home, ".ssh"),
                             os.path.join(sandbox.home, ".config"), os.path.join(sandbox.home, "AGENTS.md"),
                             "/run/user/%d/bus" % sandbox.uid]
                            + worktree_paths(repo_for_hiding)
                            + ([checkout] if checkout else []) + ([ctx.prefix] if opts.prefix else [])))
        # A path the sandbox maps onto (the home itself) cannot be "hidden"; only real leaks count.
        hidden = [p for p in hidden if p not in (sandbox.home, sandbox.work, sandbox.config, sandbox.prefix)
                  and not p.startswith(sandbox.prefix + "/")]
        report = preflight(ctx, sandbox, hidden)
        write_json(os.path.join(ctx.out, "preflight.json"), report)
        failed = [c for c in report["checks"] if not c["ok"]]
        help_env = report.get("zorn_help") or {}
        commands = [c.get("name") for c in (help_env.get("result") or {}).get("commands", [])]
        record = {
            "schema": SCHEMA,
            "date": datetime.datetime.now(datetime.timezone.utc).isoformat(timespec="seconds"),
            "prompt": PROMPT,
            "toolchain": {"source": "prefix" if opts.prefix else "checkout", "checkout": checkout,
                          "revision": facts["revision"], "dirty": facts["dirty"],
                          "prefix": opts.prefix and ctx.prefix,
                          "zorn_sha256": sha256_file(os.path.join(ctx.prefix, "bin", "zorn")),
                          "installed_files": {rel: digest for rel, digest in ctx.prefix_files},
                          "help_version": (help_env.get("result") or {}).get("version"),
                          "help_commands": commands, "has_doc_command": "doc" in commands},
            "harness": {"name": opts.harness, "launcher": ctx.claude, "version": version, "model": MODEL,
                        "effort": EFFORT, "allowed_tools": ALLOWED_TOOLS, "disallowed_tools": DISALLOWED_TOOLS,
                        "setting_sources": SETTING_SOURCES, "permission_mode": PERMISSION_MODE,
                        "timeout_min": opts.timeout_min, "auth": ctx.auth},
            "isolation": {"sandbox": "bwrap", "bwrap_version": run_quiet(["bwrap", "--version"]).stdout.strip(),
                          "display": opts.display, "network": "shared (model API); WebFetch/WebSearch and "
                          "curl/wget denied", "preflight_ok": report["ok"],
                          "preflight_failures": failed, "preflight_checks": len(report["checks"])},
        }
        if not report["ok"]:
            record["outcome"] = {"status": "harness-error", "reason": "isolation preflight failed"}
            write_json(os.path.join(ctx.out, "record.json"), record)
            log("isolation preflight FAILED: %s" % json.dumps(failed)[:2000])
            return 3
        log("isolation preflight passed (%d checks)" % len(report["checks"]))
        if opts.preflight_only:
            record["outcome"] = {"status": "preflight-only"}
            write_json(os.path.join(ctx.out, "record.json"), record)
            return 0
        # The session: exactly one prompt, no follow-up.
        log("running %s (%s, effort %s), limit %s min" % (opts.harness, MODEL, EFFORT, opts.timeout_min))
        run = run_agent(ctx, sandbox)
        session = analyze.analyze_session(run["events"], run["times"], run["shim_events"],
                                          run["start_mono"], ctx.work)
        init = init_facts(run["events"])
        creds.write_back()
        record["harness"]["argv"] = run["argv"]
        record["isolation"].update({"init": init, "skill_loaded": bool(init and "zorn" in (init.get("skills") or [])),
                                    "credentials_refreshed": creds.refreshed})
        record["session"] = {"exit_code": run["exit_code"], "timed_out": run["timed_out"],
                             "wall_time_s": run["wall_time_s"], "start_mono": run["start_mono"],
                             "started": datetime.datetime.fromtimestamp(run["start_wall"], datetime.timezone.utc)
                             .isoformat(timespec="seconds"), **session}
        shutil.copytree(ctx.work, os.path.join(ctx.out, "work"), symlinks=True,
                        ignore=shutil.ignore_patterns("*.zornbundle"))
        log("session ended after %.0f s; observing the frame" % run["wall_time_s"])
        try:
            frame = observe_frame(ctx, sandbox, session, ctx.work)
        except (OSError, subprocess.SubprocessError, HarnessError) as exc:
            # The session already happened; keep its record and say the observation failed.
            frame = {"observed": None, "reason": "harness error during frame observation: %s" % exc}
        record["frame"] = frame
        record["outcome"] = session_outcome(session, frame)
        success = record["outcome"]["success"]
        write_json(os.path.join(ctx.out, "record.json"), record)
        if opts.record_copy:
            write_json(opts.record_copy, record)
        log("record: %s" % os.path.join(ctx.out, "record.json"))
        log("first successful check: %s; frame observed: %s; hand-written C: %s; success: %s"
            % (session["time_to_first_successful_check_s"], frame["observed"], session["hand_written_c"], success))
        return 0
    finally:
        if sway:
            sway.stop()
        if creds:
            try:
                creds.write_back()
            except (OSError, ValueError) as exc:
                log("could not write a rotated token back: %s" % exc)
            creds.remove()
        if opts.keep:
            log("kept scratch %s (credentials removed)" % ctx.scratch)
        else:
            shutil.rmtree(ctx.scratch, ignore_errors=True)


if __name__ == "__main__":
    try:
        sys.exit(main(sys.argv[1:]))
    except HarnessError as exc:
        log("error: %s" % exc)
        sys.exit(2)
