#!/usr/bin/env python3
"""Cold-restart fixture for the managed store (DESIGN.md §10.5).

The prepared guest is a pinned x86-64 Arch Linux image with one bounded
flush-respecting ext4 store disk. The production supervisor, host stack-profile
record and §8.5.1 user/mount-namespace isolation run unchanged inside it
(tests/reboot/guest/boot.py). The controller stays outside the guest.

    python3 -B tests/reboot/vm.py --fetch --prepare
    python3 -B tests/reboot/vm.py --smoke

`--prepare` needs no root on the outer host: it installs the pinned closure into a
base-image overlay (the glibc build the host profile was reviewed against, gcc and
bubblewrap) and caches the prepared image. `--smoke` boots it three times on the same
fresh ext4 disk: bootstrap and orderly poweroff, reopen and external SIGKILL, reopen
again and orderly poweroff. Nothing is written into the repository.

This qualifies the recorded QEMU/guest/filesystem/virtual-disk combination only. It is
not a physical power-loss test, not a new libc or kernel claim, and not a release
decision.
"""

import argparse
import hashlib
import json
import os
import select
import shlex
import shutil
import socket
import subprocess
import sys
import tempfile
import time
import urllib.request
import uuid
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
GUEST_SCRIPT = "/opt/zorn-src/tests/reboot/guest/boot.py"
STORE_BYTES = 1 << 30
STORE_LABEL = "zorn-store"

QEMU_IMAGE = "Arch-Linux-x86_64-cloudimg-20261201.633489.qcow2"
QEMU_IMAGE_URL = ("https://geo.mirror.pkgbuild.com/images/v20261201.633489/" + QEMU_IMAGE)
QEMU_IMAGE_SHA256 = "5f4797b16fa8a3eb8a0fcb1bb14ba779e5f229122a23c605715ad43a4d57f361"
GUEST_KERNEL = "7.3.6-arch1-2"
GUEST_GLIBC = "2.44+r50+g1848099f063e-1"  # the build the host stack profile was reviewed against

# Pinned userspace closure. gcc/binutils/python already match in the Dec 1 image; glibc
# is replaced by the reviewed build, and the package files are installed offline.
PACKAGES = [
    ("glibc", "2.44+r50+g1848099f063e-1", "e8e4d50d45cb2bd21c9f7eabacc6a01bd5eb93dbd476f3f44d44038fc1eba417"),
    ("gcc", "16.2.1+r23+gd564253eb6c8-1", "1d79371ccf3138e3c172dd83b51560687b65ab824c1ad7e9cb41b7857ed9c55f"),
    ("gmp", "6.3.0-3", "2969061e117d2a8c19d89427b0b88e1c956a6269bc0602087d41aecd15097064"),
    ("libisl", "0.28-1", "e72fd1165d674f440ff9882b514c999423098a5852ea41fa692db65f391c98c1"),
    ("libmpc", "1.4.1-1", "880bdba957ebe5136449c7b61821e92628d7bdd43f370e5a0818d229372d3851"),
    ("mpfr", "4.2.2-1", "e765082b2c3260550887ccf34f6f0d24289fc5ca8c0949eb5c2e9937272ea80f"),
    ("bubblewrap", "0.13.1-1", "f0efc4e02138b1b1f0719f37008da58b03213122d4881cfe949681fcbd72b36e"),
    ("libcap", "2.78-1", "3e984fe1d323b1c5a5fc60fef005776a4882fbca913d6fe3c41ad11128929ed1"),
]
TRUSTED = ("zorn", "zornd", "zorn-build-job", "zorn-build-worker")
QEMU_COMMON = ["-machine", "q35,accel=kvm", "-cpu", "host", "-smp", "2", "-m", "2048",
               "-display", "none", "-nographic", "-no-reboot"]


class Failure(Exception):
    pass


def sha256_file(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for block in iter(lambda: f.read(1 << 20), b""):
            h.update(block)
    return h.hexdigest()


def readelf_build_id(path):
    out = subprocess.run(["readelf", "-n", str(path)], check=True, capture_output=True, text=True).stdout
    for line in out.splitlines():
        if "Build ID:" in line:
            return line.split("Build ID:", 1)[1].strip()
    raise Failure(f"no ELF build ID in {path}")


def package_filename(name, version):
    return f"{name}-{version}-x86_64.pkg.tar.zst"


def package_url(name, version):
    return f"https://archive.archlinux.org/packages/{name[0]}/{name}/{package_filename(name, version)}"


def manifest_sha256():
    body = json.dumps([{"name": n, "version": v, "sha256": h} for n, v, h in PACKAGES],
                      sort_keys=True).encode()
    return hashlib.sha256(body).hexdigest()


def cache_dir(args):
    if args.cache:
        path = Path(args.cache)
    elif os.environ.get("ZORN_REBOOT_CACHE"):
        path = Path(os.environ["ZORN_REBOOT_CACHE"])
    else:
        path = Path(os.environ.get("XDG_CACHE_HOME") or os.path.expanduser("~/.cache")) / "zorn-reboot"
    path.mkdir(mode=0o700, parents=True, exist_ok=True)
    os.chmod(path, 0o700)
    return path


def fetch(args):
    cache = cache_dir(args)
    targets = [(cache / QEMU_IMAGE, QEMU_IMAGE_URL, QEMU_IMAGE_SHA256)]
    targets += [(cache / "pkgs" / package_filename(n, v), package_url(n, v), h) for n, v, h in PACKAGES]
    for path, url, digest in targets:
        if path.is_file() and sha256_file(path) == digest:
            continue
        path.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
        tmp = path.with_suffix(path.suffix + ".part")
        print(f"fetching {url}", file=sys.stderr, flush=True)
        with urllib.request.urlopen(url, timeout=120) as response, open(tmp, "wb") as f:
            while block := response.read(1 << 20):
                f.write(block)
        if sha256_file(tmp) != digest:
            tmp.unlink(missing_ok=True)
            raise Failure(f"checksum mismatch for {url}")
        os.replace(tmp, path)
    print(json.dumps({"ok": True, "cache": str(cache), "image": QEMU_IMAGE_SHA256,
                      "manifest": manifest_sha256()}, sort_keys=True))
    return 0


def require_host_profile(host_bin, host):
    try:
        out = subprocess.run(["pacman", "-Q", "glibc"], capture_output=True, text=True, check=True).stdout
    except (OSError, subprocess.CalledProcessError):
        raise Failure(f"the supported profile needs Arch glibc {GUEST_GLIBC}; pacman -Q glibc failed")
    if out.split() != ["glibc", GUEST_GLIBC]:
        raise Failure(f"host glibc is {out.strip()!r}; this fixture is pinned to glibc {GUEST_GLIBC}")
    missing = [str(Path(host_bin) / name) for name in TRUSTED
               if not ((Path(host_bin) / name).is_file() and os.access(Path(host_bin) / name, os.X_OK))]
    missing += [p for p in (host, host + ".profile") if not Path(p).is_file()]
    if missing:
        raise Failure("built production binaries are missing; run make build-compiler: " + ", ".join(missing))


def preflight(args, prepared=None):
    if os.uname().sysname != "Linux" or os.uname().machine != "x86_64":
        raise Failure(f"requires x86-64 Linux, found {os.uname().sysname}/{os.uname().machine}")
    for tool in ("qemu-system-x86_64", "qemu-img", "mkfs.ext4", "dumpe2fs", "ssh", "readelf"):
        if not shutil.which(tool):
            raise Failure(f"missing required tool: {tool}")
    if not os.access("/dev/kvm", os.R_OK | os.W_OK):
        raise Failure("/dev/kvm is not available to the caller; the fixture requires KVM")
    require_host_profile(args.host_bin, args.host)
    cache = cache_dir(args)
    image = cache / QEMU_IMAGE
    if not image.is_file() or sha256_file(image) != QEMU_IMAGE_SHA256:
        raise Failure(f"pinned image is not in {cache}; run --fetch")
    for name, version, digest in PACKAGES:
        path = cache / "pkgs" / package_filename(name, version)
        if not path.is_file() or sha256_file(path) != digest:
            raise Failure(f"pinned package {path.name} is missing or changed; run --fetch")
    if prepared is not None:
        prepared = Path(prepared)
        info = json.loads(prepared.read_text())
        if info.get("image_sha256") != QEMU_IMAGE_SHA256 or info.get("manifest_sha256") != manifest_sha256():
            raise Failure("prepared image is for another image/package manifest; run --prepare --force")
        image = prepared.with_name("prepared.qcow2")
        if not image.is_file() or sha256_file(image) != info.get("prepared_sha256"):
            raise Failure("prepared image is missing or changed; run --prepare --force")
        for name, digest in info.get("guest_loaded", {}).items():
            if not isinstance(digest, str) or not digest:
                raise Failure(f"prepared image has no guest build ID for {name}; run --prepare --force")
        return info
    return None


def pick_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def qemu_version():
    return subprocess.run(["qemu-system-x86_64", "--version"], capture_output=True,
                          text=True).stdout.splitlines()[0]


class Guest:
    """One QEMU boot with the prepared root, the caller's ext4 store and a read-only share."""

    def __init__(self, root, store, repo, key, log, shares=(), seed=None):
        self.root, self.store, self.repo, self.key, self.log = root, store, repo, key, log
        self.shares, self.seed = list(shares), seed
        self.port = pick_port()
        self.proc = None
        self.log_handle = None

    def args(self):
        argv = ["qemu-system-x86_64", *QEMU_COMMON,
                "-blockdev", f"driver=file,node-name=rootf,filename={self.root}",
                "-blockdev", "driver=qcow2,node-name=root,file=rootf",
                "-device", "virtio-blk-pci,drive=root,bootindex=0"]
        if self.store is not None:
            argv += ["-blockdev", f"driver=file,node-name=storef,filename={self.store},"
                                  "cache.direct=off,cache.no-flush=off",
                     "-blockdev", "driver=raw,node-name=store,file=storef",
                     "-device", "virtio-blk-pci,drive=store,bootindex=1"]
        if self.seed is not None:
            argv += ["-blockdev", f"driver=vvfat,node-name=seed,dir={self.seed},label=CIDATA,read-only=on",
                     "-device", "virtio-blk-pci,drive=seed,bootindex=99"]
        argv += ["-virtfs", f"local,path={self.repo},mount_tag=zorn,security_model=none,readonly=on"]
        for path, tag in self.shares:
            argv += ["-virtfs", f"local,path={path},mount_tag={tag},security_model=none,readonly=on"]
        return argv + ["-netdev", f"user,id=net0,hostfwd=tcp:127.0.0.1:{self.port}-:22",
                       "-device", "virtio-net-pci,netdev=net0"]

    def start(self):
        self.log_handle = open(self.log, "wb")
        self.proc = subprocess.Popen(self.args(), stdin=subprocess.DEVNULL,
                                     stdout=self.log_handle, stderr=subprocess.STDOUT)

    def ssh_argv(self, command):
        return ["ssh", "-p", str(self.port), "-i", str(self.key),
                "-o", "BatchMode=yes", "-o", "StrictHostKeyChecking=no",
                "-o", "UserKnownHostsFile=/dev/null", "-o", "IdentitiesOnly=yes",
                "-o", "LogLevel=ERROR", "-o", "ConnectTimeout=5",
                "operator@127.0.0.1", command]

    def ssh(self, command, timeout=240, check=True):
        proc = subprocess.run(self.ssh_argv(command), capture_output=True, text=True, timeout=timeout)
        if check and proc.returncode != 0:
            raise Failure(f"guest command failed ({proc.returncode}): {command[:120]}: "
                          f"{(proc.stdout + proc.stderr)[-1500:]}")
        return proc

    def wait_ssh(self, timeout=180):
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            if self.proc.poll() is not None:
                raise Failure(f"QEMU exited before SSH was ready; see {self.log}")
            try:
                self.ssh("true", timeout=10)
                return
            except (subprocess.TimeoutExpired, Failure):
                time.sleep(2)
        raise Failure(f"guest SSH did not become ready; see {self.log}")

    def wait_ready(self, store_uuid):
        self.wait_ssh()
        deadline = time.monotonic() + 120
        last = ""
        while time.monotonic() < deadline:
            proc = self.ssh(shlex.join(["python3", "-I", "-B", GUEST_SCRIPT, "wait",
                                        "--src", "/opt/zorn-src", "--work", "/srv/zorn-store/work",
                                        "--store-uuid", store_uuid, "--timeout", "20"]),
                            check=False, timeout=40)
            if proc.returncode == 0:
                return json.loads(proc.stdout.strip().splitlines()[-1])
            last = (proc.stdout + proc.stderr)[-800:]
            time.sleep(2)
        raise Failure(f"guest did not expose the ext4 store: {last}")

    def guest_json(self, mode, expect=None, hold=False):
        command = shlex.join(["python3", "-I", "-B", GUEST_SCRIPT, mode,
                              "--src", "/opt/zorn-src", "--work", "/srv/zorn-store/work",
                              "--host", "/opt/zorn-src/runtime/build/zorn-host",
                              "--bin-dir", "/opt/zorn-src/compiler/target/debug",
                              "--expect-json", json.dumps(expect or {}, sort_keys=True)]
                             + (["--hold"] if hold else []))
        if os.environ.get("ZORN_REBOOT_DEBUG") == "1":
            command = "ZORN_REBOOT_DEBUG=1 " + command
        if hold:
            proc = subprocess.Popen(self.ssh_argv(command), stdin=subprocess.DEVNULL,
                                    stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
            deadline = time.monotonic() + 240
            while time.monotonic() < deadline:
                ready, _, _ = select.select([proc.stdout], [], [], deadline - time.monotonic())
                if not ready:
                    break
                line = proc.stdout.readline()
                if line.startswith("{"):
                    return proc, json.loads(line)
            proc.kill()
            raise Failure("guest reopen did not report a JSON result before the deadline")
        proc = self.ssh(command, timeout=240)
        return None, json.loads(proc.stdout.strip().splitlines()[-1])

    def poweroff(self, timeout=120):
        self.ssh("sudo -n systemctl poweroff", timeout=30, check=False)
        try:
            self.proc.wait(timeout=timeout)
        except subprocess.TimeoutExpired:
            self.kill()
            raise Failure("guest did not power off in time")
        self.log_handle.close()
        return self.proc.returncode

    def kill(self):
        if self.proc is not None and self.proc.poll() is None:
            self.proc.kill()
            self.proc.wait(timeout=30)
        if self.log_handle is not None:
            self.log_handle.close()

    def close(self):
        self.kill()


def dumpe2fs_uuid(path):
    out = subprocess.run(["dumpe2fs", "-h", str(path)], check=True, capture_output=True, text=True).stdout
    for line in out.splitlines():
        if line.lower().startswith("filesystem uuid:"):
            return line.split(":", 1)[1].strip()
    raise Failure(f"no filesystem UUID in {path}")


def seed_files(directory, key_pub):
    directory.mkdir(mode=0o700)
    (directory / "meta-data").write_text("instance-id: zorn-reboot-prepare\n")
    (directory / "user-data").write_text(f"""#cloud-config
users:
  - name: operator
    uid: 1000
    groups: wheel
    sudo: ALL=(ALL) NOPASSWD:ALL
    shell: /bin/bash
    ssh_authorized_keys: ["{key_pub}"]
write_files:
  - path: /etc/subuid
    content: "operator:100000:65536\\n"
  - path: /etc/subgid
    content: "operator:100000:65536\\n"
runcmd:
  - [chmod, "700", /home/operator]
""")


def guest_loaded_ids(guest):
    out = guest.ssh(
        "for f in /usr/lib/ld-linux-x86-64.so.2 /usr/lib/libc.so.6 /usr/lib/libm.so.6; "
        "do printf '%s ' \"$(basename \"$f\")\"; readelf -n \"$f\" | awk '/Build ID:/{print $3; exit}'; done").stdout
    loaded = {}
    for line in out.splitlines():
        name, _, digest = line.partition(" ")
        if digest.strip():
            loaded[name.strip()] = digest.strip()
    return loaded


def prepare(args):
    cache = cache_dir(args)
    preflight(args)
    key = cache / "id_ed25519"
    if not key.is_file():
        subprocess.run(["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-f", str(key)], check=True)
        os.chmod(key, 0o600)
    work = Path(tempfile.mkdtemp(prefix="zorn-prepare.", dir=cache))
    os.chmod(work, 0o700)
    try:
        root = work / "root.qcow2"
        subprocess.run(["qemu-img", "create", "-q", "-f", "qcow2", "-F", "qcow2",
                        "-b", str(cache / QEMU_IMAGE), str(root), "8G"], check=True)
        seed = work / "seed"
        seed_files(seed, key.with_suffix(".pub").read_text().strip())
        guest = Guest(root, None, args.repo, key, work / "console.log",
                      shares=[(cache / "pkgs", "pkgs")], seed=seed)
        try:
            guest.start()
            guest.wait_ssh()
            guest.ssh("sudo -n install -d -m 700 /srv/zorn-store /opt/zorn-src /opt/zorn-pkgs")
            guest.ssh("sudo -n modprobe 9p; "
                      "sudo -n mount -t 9p -o trans=virtio,version=9p2000.L,ro pkgs /opt/zorn-pkgs")
            packages = " ".join(shlex.quote(f"/opt/zorn-pkgs/{package_filename(n, v)}")
                                for n, v, _ in PACKAGES)
            guest.ssh(f"sudo -n pacman -U --noconfirm --overwrite '/usr/lib/*' {packages}", timeout=600)
            config = {
                "/etc/modules-load.d/zorn.conf": "9p\n9pnet_virtio\n",
                "/etc/systemd/system/zorn-reboot-store.service":
                    "[Unit]\nDescription=Prepare the zorn cold-restart store\n"
                    "After=local-fs.target\nRequiresMountsFor=/srv/zorn-store\n"
                    "ConditionPathIsMountPoint=/srv/zorn-store\n\n[Service]\nType=oneshot\n"
                    "ExecStart=/usr/bin/chown operator:operator /srv/zorn-store\n"
                    "ExecStart=/usr/bin/install -d -m 0700 -o operator -g operator /srv/zorn-store/work\n\n"
                    "[Install]\nWantedBy=multi-user.target\n",
            }
            for path, text in config.items():
                guest.ssh("sudo -n tee " + shlex.quote(path) + " >/dev/null <<'ZORN_EOF'\n"
                          + text + "ZORN_EOF")
            fstab = ("LABEL=zorn-store /srv/zorn-store ext4 defaults,nofail 0 2\n"
                     "zorn /opt/zorn-src 9p trans=virtio,version=9p2000.L,ro,nofail 0 0\n")
            guest.ssh("printf '%s' " + shlex.quote(fstab) + " | sudo -n tee -a /etc/fstab >/dev/null")
            guest.ssh("sudo -n systemctl enable zorn-reboot-store.service; "
                      "sudo -n chmod 700 /home/operator; sudo -n chown -R operator:operator /home/operator")
            loaded = guest_loaded_ids(guest)
            installed = guest.ssh("pacman -Q | sort").stdout.strip().splitlines()
            kernel = guest.ssh("uname -r").stdout.strip()
            ldd = guest.ssh("ldd --version | head -1").stdout.strip()
            tools = {name: guest.ssh(f"sha256sum {name} | cut -d' ' -f1").stdout.strip()
                     for name in ("/usr/bin/bwrap", "/usr/bin/cc", "/usr/bin/newuidmap",
                                  "/usr/bin/python3", "/usr/bin/unshare", "/usr/bin/setpriv",
                                  "/usr/bin/nm", "/usr/bin/objdump")}
            guest.poweroff()
        finally:
            guest.close()
        host_loaded = {name: readelf_build_id(path) for name, path in (
            ("ld-linux-x86-64.so.2", "/usr/lib/ld-linux-x86-64.so.2"),
            ("libc.so.6", "/usr/lib/libc.so.6"), ("libm.so.6", "/usr/lib/libm.so.6"))}
        if loaded != host_loaded:
            raise Failure(f"guest libraries do not match the host profile: {loaded} != {host_loaded}")
        if kernel != GUEST_KERNEL:
            raise Failure(f"guest kernel {kernel!r} != pinned {GUEST_KERNEL!r}")
        prepared = cache / "prepared.qcow2"
        tmp = cache / "prepared.qcow2.tmp"
        tmp.unlink(missing_ok=True)
        subprocess.run(["qemu-img", "convert", "-q", "-O", "qcow2", str(root), str(tmp)], check=True)
        os.replace(tmp, prepared)
        body = {
            "created": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
            "image": QEMU_IMAGE, "image_sha256": QEMU_IMAGE_SHA256,
            "manifest_sha256": manifest_sha256(),
            "packages": [{"name": n, "version": v, "sha256": h} for n, v, h in PACKAGES],
            "prepared_sha256": sha256_file(prepared), "guest_kernel": kernel,
            "guest_glibc": ldd, "installed": installed, "guest_loaded": loaded,
            "host_loaded": host_loaded, "tools": tools, "qemu": qemu_version(),
        }
        (cache / "prepared.json").write_text(json.dumps(body, indent=1, sort_keys=True) + "\n")
        print(json.dumps({"ok": True, "prepared_sha256": body["prepared_sha256"],
                          "guest_kernel": kernel, "guest_loaded": loaded}, sort_keys=True))
        return 0
    finally:
        if not args.keep:
            shutil.rmtree(work, ignore_errors=True)


class Session:
    """A fresh caller-private run: a prepared-image overlay plus one ext4 store disk."""

    def __init__(self, args):
        self.args = args
        self.cache = cache_dir(args)
        self.dir = Path(tempfile.mkdtemp(prefix="zorn-reboot."))
        os.chmod(self.dir, 0o700)
        self.store_uuid = str(uuid.uuid4())
        self.store = self.dir / "store.ext4"
        fd = os.open(self.store, os.O_CREAT | os.O_EXCL | os.O_WRONLY, 0o600)
        try:
            os.ftruncate(fd, STORE_BYTES)
        finally:
            os.close(fd)
        subprocess.run(["mkfs.ext4", "-q", "-F", "-L", STORE_LABEL, "-U", self.store_uuid,
                        "-E", "lazy_itable_init=0,lazy_journal_init=0", str(self.store)], check=True)
        self.root = self.dir / "root.qcow2"
        subprocess.run(["qemu-img", "create", "-q", "-f", "qcow2", "-F", "qcow2",
                        "-b", str(self.cache / "prepared.qcow2"), str(self.root)], check=True)
        self.key = self.cache / "id_ed25519"
        self.boots, self.guest = [], None

    def boot(self):
        guest = Guest(self.root, self.store, self.args.repo, self.key,
                      self.dir / f"console-{len(self.boots) + 1}.log")
        guest.start()
        ready = guest.wait_ready(self.store_uuid)
        self.boots.append({"boot_id": ready["boot_id"], "uuid_host": dumpe2fs_uuid(self.store)})
        self.guest = guest
        return guest, ready

    def close(self, keep):
        if self.guest is not None:
            self.guest.close()
        if keep:
            print(f"kept {self.dir}", file=sys.stderr)
        else:
            shutil.rmtree(self.dir, ignore_errors=True)


def check_identities(operator_uid, agent_uid):
    if operator_uid == 0 or agent_uid == 0 or operator_uid == agent_uid:
        raise Failure(f"same or root identity is not a two-UID setup: {operator_uid}, {agent_uid}")


def smoke(args):
    cache = cache_dir(args)
    info = preflight(args, prepared=cache / "prepared.json")
    session = Session(args)
    report = {"ok": False, "checks": [], "boots": [], "evidence": {
        "image": QEMU_IMAGE, "image_sha256": QEMU_IMAGE_SHA256, "prepared": info,
        "store_bytes": STORE_BYTES, "store_uuid": session.store_uuid, "qemu": qemu_version(),
        "qemu_flags": Guest(session.root, session.store, args.repo, session.key,
                            session.dir / "unused.log").args(),
    }}
    checks = report["checks"]

    def check(name, condition, **observed):
        if not condition:
            raise Failure(name + (": " + json.dumps(observed, sort_keys=True) if observed else ""))
        checks.append(name)

    try:
        t = time.monotonic()
        guest, _ = session.boot()
        rep1 = guest.guest_json("bootstrap")[1]["result"]
        check("pinned image keeps the two distinct non-root guest UIDs",
              rep1["uid"]["operator"] != rep1["uid"]["agent"]
              and 0 not in (rep1["uid"]["operator"], rep1["uid"]["agent"]), uids=rep1["uid"])
        check("the store was mounted as the prepared ext4 filesystem",
              rep1["store"]["fstype"] == "ext4" and rep1["store"]["uuid"] == session.store_uuid,
              store=rep1["store"])
        check("the production host accepted the stack-profile record",
              rep1["host_status"] == "running" and rep1["status"] == "ready"
              and rep1["profile_sha256"] == sha256_file(args.host + ".profile"), host=rep1["host_status"])
        check("the selected host binary and its profile are the built artifacts",
              rep1["host_sha256"] == sha256_file(args.host))
        check("the guest loader/libs match the profile object build IDs",
              all(f"object {name} {digest}" in rep1["profile"] for name, digest in rep1["loaded"].items()),
              loaded=rep1["loaded"])
        check("agent verification ran in the isolated worker",
              rep1["verify_ir_hash"] and rep1["verify_ir_hash"] != rep1["ir_hash"]
              and rep1["verify_added_caps"] == [])
        check("the operator checkpointed the acknowledged generation", rep1["checkpoint"]["bytes"] > 0)
        expect = {k: rep1[k] for k in ("commit_id", "ir_hash", "state_type_hash", "source_sha256")}
        expect["verify_ir_hash"] = rep1["verify_ir_hash"]
        check("orderly poweroff stops QEMU", guest.poweroff() == 0)
        report["boots"].append({"mode": "orderly", "boot_id": session.boots[0]["boot_id"],
                                "seconds": round(time.monotonic() - t, 1), "state": rep1})

        t = time.monotonic()
        guest, _ = session.boot()
        hold, rep2 = guest.guest_json("reopen", expect=expect, hold=True)
        check("a fresh channel reopens without --initial on the same commit",
              rep2.get("ok") and not rep2["result"]["expect_failures"],
              failures=rep2.get("result", {}).get("expect_failures"))
        check("the stable source reply is unchanged after the orderly shutdown",
              rep2["result"]["source_sha256"] == expect["source_sha256"])
        check("the acknowledged verify candidate was not installed",
              rep2["result"]["ir_hash"] == expect["ir_hash"])
        check("the ext4 marker survived the orderly shutdown",
              any(item.get("role") == "bootstrap" for item in rep2["result"]["marker"]))
        guest.kill()
        if hold.poll() is None:
            hold.kill()
        hold.wait(timeout=30)
        check("an external SIGKILL stopped the live guest", guest.proc.returncode is not None
              and guest.proc.returncode < 0, returncode=guest.proc.returncode)
        report["boots"].append({"mode": "unclean", "boot_id": session.boots[1]["boot_id"],
                                "seconds": round(time.monotonic() - t, 1), "state": rep2["result"]})

        t = time.monotonic()
        guest, _ = session.boot()
        rep3 = guest.guest_json("reopen", expect=expect)[1]
        check("the store reopens again after the unclean stop, on the same commit",
              rep3.get("ok") and not rep3["result"]["expect_failures"],
              failures=rep3.get("result", {}).get("expect_failures"))
        check("the marker and journals survive the unclean stop",
              len([m for m in rep3["result"]["marker"] if m.get("role") == "bootstrap"]) == 1
              and rep3["result"]["store_journals"]["cell"]["last_seq"]
              >= rep1["store_journals"]["cell"]["last_seq"])
        check("the same ext4 filesystem UUID is observed on every boot",
              len({b["uuid_host"] for b in session.boots}) == 1
              and all(b["state"]["store"]["uuid"] == session.store_uuid
                      for b in report["boots"] if "state" in b),
              uuids=[b["uuid_host"] for b in session.boots])
        check("each boot has a different kernel boot ID",
              len({b["boot_id"] for b in session.boots}) == len(session.boots),
              boot_ids=[b["boot_id"] for b in session.boots])
        check("orderly poweroff stops QEMU after recovery", guest.poweroff() == 0)
        report["boots"].append({"mode": "orderly-after-kill", "boot_id": session.boots[2]["boot_id"],
                                "seconds": round(time.monotonic() - t, 1), "state": rep3["result"]})
        report["ok"] = True
    except (Failure, OSError, subprocess.SubprocessError, ValueError, KeyError) as e:
        report["error"] = str(e)
    finally:
        session.close(args.keep)
    if report["ok"]:
        report["evidence"]["boot_ids"] = [b["boot_id"] for b in report["boots"]]
    print(json.dumps(report, indent=1, sort_keys=True))
    return 0 if report["ok"] else 1


def main(argv=None):
    p = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    p.add_argument("--smoke", action="store_true")
    p.add_argument("--fetch", action="store_true")
    p.add_argument("--prepare", action="store_true")
    p.add_argument("--check", action="store_true")
    p.add_argument("--check-identities", nargs=2, type=int, metavar=("OPERATOR_UID", "AGENT_UID"))
    p.add_argument("--cache")
    p.add_argument("--repo", default=str(ROOT))
    p.add_argument("--host-bin", default=str(ROOT / "compiler" / "target" / "debug"))
    p.add_argument("--host", default=str(ROOT / "runtime" / "build" / "zorn-host"))
    p.add_argument("--force", action="store_true")
    p.add_argument("--keep", action="store_true")
    args = p.parse_args(argv)
    try:
        if args.check_identities:
            check_identities(*args.check_identities)
            print(json.dumps({"ok": True, "operator_uid": args.check_identities[0],
                              "agent_uid": args.check_identities[1]}, sort_keys=True))
            return 0
        if args.fetch:
            return fetch(args)
        if args.prepare:
            if not args.force and (cache_dir(args) / "prepared.json").is_file():
                preflight(args, prepared=cache_dir(args) / "prepared.json")
                print(json.dumps({"ok": True, "skipped": "prepared image already matches the manifest"},
                                 sort_keys=True))
                return 0
            return prepare(args)
        if args.smoke:
            return smoke(args)
        preflight(args)
        print(json.dumps({"ok": True, "checks": ["preflight"]}, sort_keys=True))
        return 0
    except (Failure, OSError) as e:
        print(json.dumps({"ok": False, "error": str(e)}, sort_keys=True))
        return 2


if __name__ == "__main__":
    sys.exit(main())
