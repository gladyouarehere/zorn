#!/usr/bin/env python3
"""Orderly cold restart of the disk-backed managed store (DESIGN.md §10.5).

Boots the pinned guest three times on one caller-private ext4 disk: seed once, submit a
checked same-IR state repair and an operator-approved capability edit, take an acknowledged
operator checkpoint and power off orderly; reopen without `--initial` on a fresh channel;
reopen again and look both receipts up read-only. The independent oracle checks the surviving
journals and receipt occurrences, not the service's claims.

    python3 -B tests/reboot/clean.py [--keep]

Exit codes: 0 with an accepting oracle report; 1 on a failed check or oracle rejection; 2 on
a missing prerequisite or preflight refusal.
"""

import argparse
import json
import subprocess
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
sys.path.insert(0, str(HERE))
import oracle  # noqa: E402  the independent check
import vm  # noqa: E402  the pinned guest fixture


def arguments():
    p = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    p.add_argument("--cache")
    p.add_argument("--repo", default=str(ROOT))
    p.add_argument("--host-bin", default=str(ROOT / "compiler" / "target" / "debug"))
    p.add_argument("--host", default=str(ROOT / "runtime" / "build" / "zorn-host"))
    p.add_argument("--keep", action="store_true")
    return p.parse_args()


def reply(observations, op, role=None, last=True):
    found = [o["reply"] for o in observations
             if o.get("op") == op and (role is None or o.get("proposal") == role)]
    if not found:
        suffix = f" for {role}" if role else ""
        raise vm.Failure(f"the guest did not record a {op} observation{suffix}")
    return found[-1] if last else found[0]


def boot_record(role, evidence, session):
    return {"role": role, "id": evidence["boot_id"],
            "store_uuid": evidence["store"]["uuid"],
            "disk": f"ext4:{session.store_uuid}:{vm.STORE_LABEL}",
            "host": f"zorn-host:{evidence['host_sha256']}:{evidence['profile_sha256']}",
            "uids": {"operator": evidence["uid"]["operator"], "agent": evidence["uid"]["agent"]},
            "shutdown": "orderly"}


def journal_commits(raw):
    """The commit occurrences the controller saves outside the guest, by proposal note."""
    commits = {}
    for line in raw.splitlines():
        row = json.loads(line)
        if row.get("type") == "commit":
            commits[row["note"]] = {key: row.get(key) for key in
                                    ("seq", "parent", "ir_hash", "state_type_hash", "grants", "gen")}
    return commits


def run(args, prepared):
    report = {"ok": False, "case": "clean", "checks": [], "boots": []}
    checks = report["checks"]

    def check(name, condition, **observed):
        if not condition:
            detail = ": " + json.dumps(observed, sort_keys=True) if observed else ""
            raise vm.Failure(name + detail)
        checks.append(name)

    host_sha, profile_sha = vm.sha256_file(args.host), vm.sha256_file(args.host + ".profile")
    session = vm.Session(args)
    transcript = {"case": "clean", "boots": [], "journals": {}, "observations": []}
    restored = []
    try:
        guest, ready = session.boot()
        _, seeded = guest.guest_json("clean-seed")
        check("the seed boot completed the live sequence", seeded.get("ok"),
              error=seeded.get("error"))
        seed = seeded["result"]
        evidence = seed["evidence"]
        check("the seed driver observed the boot the controller booted",
              evidence["boot_id"] == ready["boot_id"], boot=evidence["boot_id"])
        transcript["boots"].append(boot_record("seed", evidence, session))
        transcript["journals"][evidence["boot_id"]] = seed["journals"]
        transcript["observations"] += seed["observations"]
        check("the seed boot shut down orderly", guest.poweroff() == 0)

        seed_obs = seed["observations"]
        inspections = [o["reply"] for o in seed_obs if o["op"] == "inspect"]
        install, repair_head, head = inspections[0], inspections[1], inspections[-1]
        before = reply(seed_obs, "state", last=False)["value"]["marker"]
        repair = reply(seed_obs, "submit", "repair")
        pending = reply(seed_obs, "submit", "capability")
        approved = reply(seed_obs, "proposal", "capability")
        checkpoint = reply(seed_obs, "checkpoint")
        after = reply(seed_obs, "state")["value"]["marker"]
        check("the seed is the capability-free fixture program",
              install["granted"] == [] and install["status"] == "ready", inspect=install)
        check("the same-IR repair committed against the seed head",
              repair["status"] == "committed", receipt=repair)
        check("the repair moved the marker 41 -> 42 without a new program",
              before == 41 and after == 42 and repair_head["ir_hash"] == install["ir_hash"]
              and repair_head["commit_id"] == repair["commit_id"],
              before=before, after=after, repair=repair_head)
        check("the capability edit waited for its exact operator approval",
              pending["status"] == "pending" and approved["status"] == "committed"
              and approved["proposal_id"] == pending["proposal_id"],
              pending=pending, approved=approved)
        check("the head grants exactly the approved capability",
              head["granted"] == ["log"] and head["commit_id"] == approved["commit_id"], head=head)
        check("the operator acknowledged a request checkpoint",
              checkpoint["bytes"] > 0 and isinstance(checkpoint["tick"], int), checkpoint=checkpoint)

        ids = {"repair_id": repair["proposal_id"], "capability_id": pending["proposal_id"]}
        for index in (1, 2):
            guest, ready = session.boot()
            _, reopened = guest.guest_json("clean-reopen", expect=ids)
            check(f"reopen {index} completed without --initial", reopened.get("ok"),
                  error=reopened.get("error"))
            result = reopened["result"]
            evidence = result["evidence"]
            check(f"reopen {index} observed its own fresh boot",
                  evidence["boot_id"] == ready["boot_id"], boot=evidence["boot_id"])
            transcript["boots"].append(boot_record("reopen", evidence, session))
            transcript["journals"][evidence["boot_id"]] = result["journals"]
            transcript["observations"] += result["observations"]
            obs = result["observations"]
            seen = reply(obs, "inspect", last=False)
            repair_receipt = reply(obs, "proposal", "repair", last=False)
            cap_receipt = reply(obs, "proposal", "capability", last=False)
            marker = reply(obs, "state", last=False)["value"]["marker"]
            restored.append(seen.get("restored_tick"))
            check(f"reopen {index} recovered the approved head and its grants",
                  seen["commit_id"] == approved["commit_id"]
                  and seen["ir_hash"] == head["ir_hash"] and seen["granted"] == ["log"],
                  head=seen)
            check(f"reopen {index} respects the acknowledged checkpoint",
                  isinstance(seen.get("restored_tick"), int)
                  and seen["restored_tick"] >= checkpoint["tick"],
                  restored=seen.get("restored_tick"), checkpoint=checkpoint["tick"])
            check(f"reopen {index} keeps the +1 repair exactly once", marker == 42, marker=marker)
            check(f"reopen {index} correlates both receipts with their commits",
                  repair_receipt["status"] == "committed"
                  and repair_receipt["commit_id"] == repair["commit_id"]
                  and cap_receipt["status"] == "committed"
                  and cap_receipt["commit_id"] == approved["commit_id"],
                  repair=repair_receipt, capability=cap_receipt)
            check(f"reopen {index} shut down orderly", guest.poweroff() == 0)

        boot_ids = [b["id"] for b in transcript["boots"]]
        check("three distinct boots used one store and one selected host",
              len(set(boot_ids)) == 3
              and {b["store_uuid"] for b in transcript["boots"]} == {session.store_uuid}
              and {b["host"] for b in transcript["boots"]}
              == {f"zorn-host:{host_sha}:{profile_sha}"}, boots=transcript["boots"])
        check("both principals were distinct non-root UIDs on every boot",
              all(b["uids"]["operator"] != 0 and b["uids"]["agent"] != 0
                  and b["uids"]["operator"] != b["uids"]["agent"]
                  for b in transcript["boots"]), boots=transcript["boots"])
        verified = oracle.verify(transcript)
        check("the independent oracle accepted the cold-restart transcript", verified["ok"])
        report["oracle"] = verified
        report["evidence"] = {
            "case": "clean", "store_uuid": session.store_uuid,
            "prepared_sha256": prepared.get("prepared_sha256"), "host_sha256": host_sha,
            "profile_sha256": profile_sha, "boot_ids": boot_ids,
            "before_marker": before, "after_marker": after,
            "repair": repair, "capability": approved, "checkpoint": checkpoint,
            "restored_ticks": restored,
            "journal_commits": journal_commits(seed["journals"]["cell"]),
        }
        report["ok"] = True
    except (vm.Failure, oracle.Rejection, oracle.NotStrict, OSError,
            subprocess.SubprocessError, ValueError, KeyError) as e:
        report["error"] = str(e)
    finally:
        session.close(args.keep)
    print(json.dumps(report, indent=1, sort_keys=True))
    return 0 if report["ok"] else 1


def main():
    args = arguments()
    try:
        subprocess.run(["make", "-s", "build-compiler"], cwd=args.repo, check=True)
        prepared = vm.preflight(args, prepared=vm.cache_dir(args) / "prepared.json")
    except (vm.Failure, OSError, subprocess.SubprocessError) as e:
        print(json.dumps({"ok": False, "error": str(e)}, sort_keys=True))
        return 2
    return run(args, prepared)


if __name__ == "__main__":
    sys.exit(main())
