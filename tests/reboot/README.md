# Cold-restart fixture (v0.6)

Test equipment for [DESIGN.md §10.5](../../DESIGN.md#105-v06-disk-backed-cold-restart): boot
an ordinary Linux guest, put the complete managed store on one bounded ext4 disk, stop the
guest both orderly and externally, and reopen the same disk with the production supervisor.
QEMU is test equipment, not a runtime dependency.

`vm.py` is the controller and runs on the outer host. `guest/boot.py` runs inside the
guest and reuses `examples/managed-counter/launcher.py` for the production host, the stack
profile and the §8.5.1 user/mount-namespace isolation; only the demo's tmpfs store mount is
replaced by the ext4 mount. Neither the supervisor nor the host admission check is modified.

## Pinned recipe

| Component | Pin |
|---|---|
| image | `Arch-Linux-x86_64-cloudimg-20261201.633489.qcow2` (2026-12-01), 570,939,392 bytes |
| image SHA-256 | `5f4797b16fa8a3eb8a0fcb1bb14ba779e5f229122a23c605715ad43a4d57f361` |
| guest kernel | `7.3.6-arch1-2` (recorded by `--prepare` and checked by `--smoke`) |
| glibc | `2.44+r50+g1848099f063e-1`, installed from the Arch Linux Archive over the image's newer build |
| loader / libc / libm | `c609e8ec…`, `d320029a…`, `0bfcc019…` — the builds the host profile was reviewed against |
| gcc | `16.2.1+r23+gd564253eb6c8-1` |
| bubblewrap | `0.13.1-1` (libcap `2.78-1`) |
| package files | `PACKAGES` in `vm.py`: eight exact ALA URLs and their SHA-256 |

The base image already contains util-linux, util-linux `newuidmap`/`newgidmap`, shadow,
python3, binutils (`nm`, `objdump`, `readelf`), openssh, cloud-init and `qemu-guest-agent`.
The prepared image installs only the pinned closure above; `make` and `guile` are not
needed because the runtime host is built on the outer host and only run in the guest.

QEMU (recorded in `prepared.json` and the smoke report): `11.1.2`, `-machine
q35,accel=kvm -cpu host -smp 2 -m 2048`, virtio-blk for the root overlay and the store,
read-only 9p for the source share, user-mode networking with an SSH forward to
`127.0.0.1`. Store drive: raw ext4 with QEMU `cache.direct=off,cache.no-flush=off`
(host flushes enabled); guest mount: `ext4 defaults` (journal barriers). The root overlay
uses the default writeback cache. `-no-reboot`; an orderly shutdown exits QEMU, an external
stop is `SIGKILL` to QEMU (no guest shutdown hook can run).

The prepared image is derived from the image and the package manifest. `prepared.json`
records the image digest, manifest digest, package digests, the full `pacman -Q` list,
guest kernel, loader/libc/libm build IDs, selected guest executable digests and the
prepared image's own SHA-256.

Selected guest executable digests recorded by `--prepare`:

| path | SHA-256 |
|---|---|
| `/usr/bin/bwrap` | `33516b9cd1fa6432307ad71f23765fa30604b0a8d769dac0d2ba054e85aeec83` |
| `/usr/bin/cc` | `8aac907d6fbf40394b424b5fa4a2ad1aa291dac7d3a0315c5b415c1f5ace1287` |
| `/usr/bin/newuidmap` | `1f3bea7d45ae8168d6eac9101876429e25664d44fff689714c2b5d5cce052a00` |
| `/usr/bin/python3` | `2f02aa4f93265e0ad19d8ffaaef9703d515921c14474a451b8e2d83c583ca233` |
| `/usr/bin/unshare` | `e4e385ae4accf4af5302c4bb32859355b1c640315bef56ce73d31b8b1f97fdc0` |
| `/usr/bin/setpriv` | `d12c6ed1085a2997b791ff40a4b9a3d4f3d865b67af3051b62a64112bbf8cb53` |
| `/usr/bin/nm` | `b16707aadd1c1953f51fa32d462b2d463a54031f7a743d63e8333c6bf3985abd` |
| `/usr/bin/objdump` | `9273687d5b7323cb103300f4facb847276657995ea6d5e5e6e25c97f4fc4594e` |

## Prerequisites

x86-64 Linux with KVM, QEMU and `qemu-img`, e2fsprogs (`mkfs.ext4`, `dumpe2fs`), OpenSSH
client, `readelf`, Python 3.9+, and the *pinned host glibc* above (`pacman -Q glibc`).
The outer host is only the controller; it never needs root, loop devices, libvirt or a
shared writable directory. `make build-compiler` must have produced
`compiler/target/debug/{zorn,zornd,zorn-build-job,zorn-build-worker}`
and `runtime/build/zorn-host` with its `.profile`.

Download and prepare once into `$XDG_CACHE_HOME/zorn-reboot` (or `--cache DIR`):

```sh
make build-compiler
python3 -B tests/reboot/vm.py --fetch
python3 -B tests/reboot/vm.py --prepare
python3 -B tests/reboot/vm.py --smoke
```

`--prepare` fails without network; `--smoke` runs offline from the prepared image and a
fresh private `mkdtemp` directory. `--keep` keeps the run directory for inspection;
fixture output is never written into the repository.

## What `--smoke` does

1. Creates a caller-owned private temp directory, a qcow2 overlay of the prepared image and
   a new 1 GiB raw ext4 file (`-U` a fresh UUID, label `zorn-store`). It refuses to overwrite
   either path and never touches a block device.
2. Boots the guest with the store disk and a read-only 9p share of this checkout. Waits as
   the operator until the store is mounted as **ext4** with the expected UUID, the source
   share is mounted and `bwrap`/`cc`/`nm`/`objdump`/`newuidmap` exist.
3. As the operator, enters the §8.5.1 user/mount namespace (operator UID and the first
   subordinate UID, e.g. 1000 and 100000), copies the trusted binaries, bootstraps the
   counter with `--initial` and a fresh delegated stream, then:
   reads `inspect`/`source`, runs an agent `verify` in the isolated build worker, takes an
   operator `checkpoint`, records the journals read-only by the operator, appends a marker
   to the ext4 store and stops the daemon. The controller then powers the guest off
   orderly.
4. Boots the same disk. Starts `zornd` **without `--initial`** with a fresh socketpair,
   checks the same commit/IR/state/source, holds the live daemon and kills QEMU with
   `SIGKILL` from outside.
5. Boots once more, reopens again without `--initial`, checks the marker, journals and
   commit survived, and powers off orderly.

The report lists the checked facts, the three distinct kernel boot IDs, the host/guest UID
values, the ext4 UUID observed on each boot, the QEMU flags and the prepared-image
provenance.

Negative checks (both exit non-zero without booting):

```sh
python3 -B tests/reboot/vm.py --check --cache /nonexistent
python3 -B tests/reboot/vm.py --check-identities 1000 1000
```

## Scenario-driver surface

`guest/boot.py` exposes the reusable pieces:

- `wait`: store/UUID/source/tool readiness as the operator.
- `bootstrap` / `reopen`: the managed-counter lifecycle above. `reopen --hold` prints the
  observation and keeps the daemon and delegated stream alive for an external stop.
- `observe --store DIR`: read-only ledger/journal digests for the operator.

`vm.py` exposes `Session.boot()` (returns the running `Guest` and its readiness record) and
`Guest.ssh`, `guest_json`, `poweroff` and `kill`. Drivers that need their own live program
add a mode to `guest/boot.py` or import `RebootDemo`; they must not bypass the user/mount
namespace, and they keep their observations outside the guest.

## Verified fixture

On this revision `--fetch`, `--prepare`, and `--smoke` passed; the smoke ran 18 checks over
three kernel boots (orderly poweroff, live external `SIGKILL`, orderly poweroff after
recovery) with the prepared image
`69a53d0a0e8b59af0d90f00131080b39d1d4887e31d4a3b69417a105c57e0678`. The report prints the
boot IDs, ext4 UUID, UIDs, host/profile digests and QEMU flags for that run. The
missing-image check and the same-UID check both exited 2 with a structured error.

## Limits

This is one recorded QEMU/guest/glibc/ext4/virtual-disk combination, not physical
power-loss durability, not a new libc or kernel, not a freestanding target and not general
production readiness. The guest's SSH key is a test key confined to the disposable VM and
stored in the caller's cache; the guest is reachable only on `127.0.0.1`. The store is
bounded by its 1 GiB filesystem, not by the per-domain 64 MiB managed quota. An
unavailable prerequisite or failed boot is a no-go, never a skip.
