#!/usr/bin/env python3
"""Acknowledged and uncertain managed updates across loss of the guest OS (DESIGN.md §§7.8, 8.5.1, 10.5).

Each independent case starts on a fresh 1 GiB ext4 store, acts through the production
managed CLI under two real non-root UIDs, cuts QEMU externally (`SIGKILL`, no guest sync or
shutdown hook), then reopens the same disk twice with a fresh delegated channel, no seed and
no mutation before the first query. Observations and both raw journals are captured read-only
by the operator; the resulting transcript is checked by the independent `oracle.py`.

Cut points are causal, never sleeps: the pending capability receipt, the acknowledged operator
approval with its committed receipt and request checkpoint, the acknowledged repair commit
publication and the never-sent control are observed before the cut. A lost reply is
the exact `E_TRANSPORT` the real client emits when the delegated stream's reply is discarded.

This is a stopped guest with lost RAM, not a controller-cache power-loss test. An ordinary
daemon kill or normal host shutdown is not this experiment; the external QEMU kill is.

The only shared touch is `guest/boot.py` gaining `unclean-seed` / `unclean-reopen` next to
`bootstrap` / `reopen` (recorded on tk-28459a). `vm.py`, `oracle.py`, the fixture sources and
the production binaries are unchanged.
"""

import argparse
import json
import subprocess
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
sys.path.insert(0, str(HERE))

import oracle
import vm

CASES = ("unclean_pending", "unclean_approved", "unclean_lost_reply", "unclean_never_sent")


def parse_args(argv):
    p = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    p.add_argument("--cache", help="prepared-image cache (default $XDG_CACHE_HOME/zorn-reboot)")
    p.add_argument("--repo", default=str(ROOT), help="checkout shared read-only with the guest")
    p.add_argument("--host-bin", default=str(ROOT / "compiler" / "target" / "debug"))
    p.add_argument("--host", default=str(ROOT / "runtime" / "build" / "zorn-host"))
    p.add_argument("--keep", action="store_true", help="keep every case's private run directory")
    p.add_argument("--case", action="append", choices=CASES, help="run only this case (repeatable)")
    return p.parse_args(argv)


def host_identity(seed):
    return "x86_64-unknown-linux-gnu/glibc/" + seed["host_sha256"]


def disk_identity(info, session):
    return f"prepared:{info['prepared_sha256']}/ext4:{session.store_uuid}"


def boot_entry(role, boot_id, facts, session, info, shutdown):
    store = facts["store"]
    if store.get("fstype") != "ext4" or store.get("uuid") != session.store_uuid:
        raise RuntimeError(f"boot {boot_id}: store is not the prepared ext4 filesystem: {store}")
    uids = facts["uids"]
    if 0 in uids.values() or uids["operator"] == uids["agent"]:
        raise RuntimeError(f"boot {boot_id}: principals are not two distinct non-root UIDs: {uids}")
    return {"role": role, "id": boot_id, "store_uuid": session.store_uuid,
            "disk": disk_identity(info, session), "host": host_identity(facts),
            "uids": uids, "shutdown": shutdown}


def envelope(reply, what):
    if not reply or not reply.get("ok"):
        raise RuntimeError(f"{what} failed: {reply}")
    return reply["result"]


def run_case(args, info, case):
    session = vm.Session(args)
    report = {"case": case, "ok": False, "checks": []}
    seed_guest = seed_proc = None
    try:
        # Seed boot: act, observe causally, then hold for the external cut.
        guest, ready = session.boot()
        seed_proc, reply = guest.guest_json("unclean-seed", expect={"case": case}, hold=True)
        seed = envelope(reply, "seed boot")
        if seed["boot_id"] != ready["boot_id"]:
            raise RuntimeError("seed boot id differs from the readiness record")
        report["checks"].append("seed boot on a fresh ext4 disk under two non-root UIDs")
        guest.kill()
        seed_guest = guest
        if seed_proc.poll() is None:
            seed_proc.kill()
        seed_proc.wait()

        # First reopen: the surviving journal prefix is captured before the daemon repairs it.
        guest, ready = session.boot()
        first = envelope(guest.guest_json("unclean-reopen", expect={"case": case})[1], "first reopen")
        if first["boot_id"] != ready["boot_id"]:
            raise RuntimeError("first reopen boot id differs from the readiness record")
        if guest.poweroff() != 0:
            raise RuntimeError("the first reopened guest did not power off cleanly")
        report["checks"].append("first reopen on the same disk under a fresh boot id")

        # Second reopen: no reseed, no mutation before the queries, and the same bytes.
        guest, ready = session.boot()
        second = envelope(guest.guest_json("unclean-reopen", expect={"case": case})[1], "second reopen")
        if second["boot_id"] != ready["boot_id"]:
            raise RuntimeError("second reopen boot id differs from the readiness record")
        if first["journals"] != second["prior"]:
            raise RuntimeError("a stopped store changed between the two reopens")
        if guest.poweroff() != 0:
            raise RuntimeError("the second reopened guest did not power off cleanly")
        report["checks"].append("a second reopen saw identical bytes before any mutation")

        boots = [boot_entry("seed", seed["boot_id"], seed, session, info, "cut"),
                 boot_entry("reopen", first["boot_id"], first, session, info, "orderly"),
                 boot_entry("reopen", second["boot_id"], second, session, info, "orderly")]
        if len({boot["id"] for boot in boots}) != 3:
            raise RuntimeError("a kernel boot id was reused")
        transcript = {
            "case": case,
            "boots": boots,
            "journals": {seed["boot_id"]: first["prior"],
                         first["boot_id"]: first["journals"],
                         second["boot_id"]: second["journals"]},
            "observations": seed["observations"] + first["observations"] + second["observations"],
        }
        report["transcript"] = transcript
        try:
            result = oracle.verify(transcript, oracle.Expectations.load())
        except oracle.Rejection as e:
            report["error"] = f"the oracle rejected the transcript: {e}"
            return report
        if not result.get("ok"):
            raise RuntimeError(f"the oracle rejected the transcript: {result}")
        report["oracle"] = result
        report["ok"] = True
        return report
    finally:
        if seed_proc is not None and seed_proc.poll() is None:
            seed_proc.kill()
            seed_proc.wait()
        if seed_guest is not None:
            seed_guest.close()
        session.close(args.keep)


def main(argv=None):
    args = parse_args(argv)
    try:
        info = vm.preflight(args, prepared=vm.cache_dir(args) / "prepared.json")
    except (vm.Failure, OSError, ValueError) as e:
        print(json.dumps({"ok": False, "error": str(e)}, sort_keys=True))
        return 2
    reports = []
    for case in args.case or list(CASES):
        try:
            reports.append(run_case(args, info, case))
        except (oracle.Rejection, RuntimeError, vm.Failure, OSError,
                subprocess.SubprocessError, ValueError, KeyError) as e:
            reports.append({"case": case, "ok": False, "error": str(e)})
    ok = all(report["ok"] for report in reports)
    print(json.dumps({"ok": ok, "cases": reports}, indent=1, sort_keys=True))
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
