#!/usr/bin/env python3
"""Independent offline oracle for the v0.6 cold-restart claim (DESIGN.md §§7.8, 8.5.1, 10.5).

The oracle never starts QEMU, a managed daemon, the CLI or the compiler. Expected marker
values, exact submission sources and nonces, and the permitted terminal outcomes come from
`fixtures/expectations.json`. Identifiers that only a live run can produce (commit ids,
program/state hashes, boot ids, filesystem UUIDs) are supplied by the controller and are
correlated with the independently read journal rows. Nothing produced by the system under
test is used as an expected value.

Transcript schema (the observation keys shared with `clean.py` and `unclean.py`):

    {
      "case": "clean" | "unclean_pending" | "unclean_approved" | "unclean_lost_reply" |
              "unclean_never_sent",
      "boots": [
        {"role": "seed" | "reopen", "id": "<boot id>", "store_uuid": "<fs UUID>",
         "disk": "<image/disk identity>", "host": "<selected host/profile>",
         "uids": {"operator": <uid>, "agent": <uid>},
         "shutdown": "orderly" | "cut" | "running"},
        ...
      ],
      "journals": {
        "<boot id>": {"cell": "<raw cell/journal.ndjson>",
                       "control": "<raw control/ledger.ndjson>"},
        ...
      },
      "observations": [
        {"boot": "<boot id>", "op": "inspect" | "source" | "state" | "verify" | "submit" |
                                      "proposal" | "review" | "decision" | "checkpoint",
         "proposal": "repair" | "capability" | "unsent",   # where applicable
         "reply": <RPC result, or an error object/envelope>},
        ...
      ]
    }

A reply may be the bare RPC result/error object or the CLI envelope (`{"ok": ..., "result":
...}` / `{"ok": false, "error": ...}`). Journal captures are raw NDJSON. Only complete,
newline-terminated rows are evidence; a torn tail is allowed only for a boot that ended in
an external cut. The control ledger's own per-row SHA-256 is verified here as well.

CLI:
    python3 -B tests/reboot/oracle.py --self-test
    python3 -B tests/reboot/oracle.py --transcript <file> [--fixtures <dir>]

`--self-test` accepts synthetic clean and unclean transcripts and rejects the mutations named
by the ticket (a second same-IR repair, a lost acknowledged commit, an unapproved grant, a
reinitialized state, a reused boot id, another disk, and more). It needs no VM or CLI.
"""

import argparse
import copy
import hashlib
import json
import re
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
FIXTURES = HERE / "fixtures"
U64_MAX = (1 << 64) - 1
HEX64 = re.compile(r"[0-9a-f]{64}\Z")
HEX32 = re.compile(r"[0-9a-f]{32}\Z")
TRANSITIONS = {"start", "patch", "rollback-code", "rollback-snapshot"}
CHECKPOINT_REASONS = {"request", "periodic", "shutdown", "restart", "fault-restore"}
SELECTION_OPS = {
    "inspect",
    "source",
    "state",
    "verify",
    "submit",
    "proposal",
    "review",
    "decision",
    "checkpoint",
}
RECEIPT_STATUSES = {
    "pending",
    "dispatching",
    "committed",
    "denied",
    "failed",
    "not_committed",
}
LEDGER_OPS = {
    "operator_bootstrap",
    "supervisor_root",
    "supervisor_first_backoff",
    "agent_submit",
    "operator_approve",
    "operator_deny",
    "operator_recheck_failed",
    "supervisor_finish",
    "restart",
}


class Rejection(AssertionError):
    """The observations do not support the claimed durable outcome."""


def fail(message):
    raise Rejection(message)


def need(condition, message):
    if not condition:
        fail(message)


def is_int(value):
    return isinstance(value, int) and not isinstance(value, bool)


def is_u64(value):
    return is_int(value) and 0 <= value <= U64_MAX


def is_hex64(value):
    return isinstance(value, str) and HEX64.match(value) is not None


def is_hex32(value):
    return isinstance(value, str) and HEX32.match(value) is not None


def is_name(value):
    return isinstance(value, str) and bool(value)


def sha256_hex(data):
    return hashlib.sha256(data).hexdigest()


class NotStrict(ValueError):
    pass


def _pairs(pairs):
    keys = [key for key, _ in pairs]
    if len(set(keys)) != len(keys):
        raise NotStrict(f"duplicate key {keys}")
    return dict(pairs)


def _no_float(text):
    raise NotStrict(f"non-integer number {text}")


def strict_loads(text):
    """One JSON value, exact integers, no duplicates, fractions, exponents or constants."""
    if isinstance(text, bytes):
        text = text.decode("utf-8")
    return json.loads(
        text, object_pairs_hook=_pairs, parse_float=_no_float, parse_constant=_no_float
    )


def _grant_list(value, where):
    need(isinstance(value, list), f"{where}: grants are not an array")
    for grant in value:
        need(is_name(grant), f"{where}: empty or non-string grant")
    need(
        all(a < b for a, b in zip(value, value[1:])),
        f"{where}: grants are not sorted and unique",
    )
    return value


class Expectations:
    def __init__(self, root, document):
        self.root = Path(root)
        self.doc = document

    @classmethod
    def load(cls, path=None):
        path = Path(path) if path else FIXTURES / "expectations.json"
        document = strict_loads(path.read_text(encoding="utf-8"))
        return cls(path.parent, document)

    @property
    def cell(self):
        return self.doc["cell"]

    @property
    def type_name(self):
        return self.doc["type"]

    @property
    def seed(self):
        return self.doc["seed"]

    def case(self, name):
        need(name in self.doc["cases"], f"unknown transcript case {name!r}")
        return self.doc["cases"][name]

    def source(self, role, base_ir_hash=None, state_type_hash=None):
        """Return the prepared source, binding `{{ir_hash}}` and the old-layout type hash.

        The patch grammar requires the base program hash in the patch header and the migration
        requires the base state type hash. Both come from the same saved base reply; the
        placeholder text makes that binding explicit and independent of any particular run.
        """
        key = "capability" if role == "unsent" else role
        text = (self.root / self.doc[key]["source"]).read_text(encoding="utf-8")
        if base_ir_hash is None and state_type_hash is None:
            return text
        need(
            is_hex64(base_ir_hash) and is_hex64(state_type_hash),
            f"fixture {key}: base hashes are not 64 lowercase hex digits",
        )
        text = text.replace("{{ir_hash}}", base_ir_hash)
        text = text.replace("{{type_hash:" + self.type_name + "}}", state_type_hash)
        need(
            "{{" not in text,
            f"fixture {key}: unbound placeholder in the prepared source",
        )
        return text

    def role_doc(self, role):
        return self.doc["capability" if role in {"capability", "unsent"} else role]

    def nonce(self, role):
        key = "capability" if role == "unsent" else role
        nonce = self.doc["nonces"][key]
        need(is_hex32(nonce), f"fixture nonce for {key} is not 32 lowercase hex digits")
        return nonce

    def proposal_id(self, role, base_commit, base_ir_hash, state_type_hash):
        """DESIGN.md §8.5.1: SHA-256 over the exact canonical proposal preimage."""
        preimage = {
            "zorn": "proposal/v1",
            "base_commit": base_commit,
            "base_ir_hash": base_ir_hash,
            "cell": self.cell,
            "nonce": self.nonce(role),
            "source": self.source(role, base_ir_hash, state_type_hash),
        }
        raw = json.dumps(
            preimage, sort_keys=True, separators=(",", ":"), ensure_ascii=False
        ).encode("utf-8")
        return sha256_hex(raw)


def _split_complete(raw, where, allow_torn):
    need(isinstance(raw, str), f"{where}: journal must be raw text")
    parts = raw.split("\n")
    tail = parts.pop()
    if tail and not allow_torn:
        fail(
            f"{where}: unterminated journal tail on a boot that did not end in an external cut"
        )
    for line in parts:
        need(line != "", f"{where}: blank journal line")
    return parts


class JournalView:
    def __init__(self, rows, commits, checkpoints):
        self.rows = rows
        self.commits = commits
        self.checkpoints = checkpoints

    def head(self):
        need(self.commits, "cell journal contains no commit")
        return max(self.commits.values(), key=lambda row: row["seq"])


def _parse_journal(raw, where, allow_torn):
    lines = _split_complete(raw, where, allow_torn)
    rows, commits, checkpoints = [], {}, []
    previous_seq = 0
    active = None
    last_gen = 0
    last_commit_tick = 0
    for line in lines:
        try:
            row = strict_loads(line)
        except (ValueError, NotStrict) as error:
            fail(f"{where}: invalid JSON record: {error}")
        need(isinstance(row, dict), f"{where}: journal record is not an object")
        need(
            {"seq", "time", "type"} <= set(row), f"{where}: record lacks seq/time/type"
        )
        seq = row["seq"]
        need(
            is_u64(seq) and seq > previous_seq,
            f"{where}: journal seq does not increase",
        )
        need(is_int(row["time"]), f"{where}: record time is not an integer")
        kind = row["type"]
        need(isinstance(kind, str), f"{where}: record type is not a string")
        if kind == "commit":
            transition = row.get("transition")
            need(
                transition in TRANSITIONS,
                f"{where}: commit {seq} has an unknown transition",
            )
            generation = row.get("gen")
            need(
                is_u64(generation) and generation > last_gen,
                f"{where}: commit {seq} generation does not increase",
            )
            parent = row.get("parent")
            need(
                parent is None or is_u64(parent),
                f"{where}: commit {seq} parent is invalid",
            )
            need(
                parent == active,
                f"{where}: commit {seq} parent does not match the active commit",
            )
            if active is None:
                need(transition == "start", f"{where}: the root commit is not a start")
            else:
                need(transition != "start", f"{where}: a later commit repeats start")
            for key in ("artifact", "ir_hash", "state_type_hash"):
                need(
                    is_hex64(row.get(key)),
                    f"{where}: commit {seq} {key} is not 64 lowercase hex",
                )
            base = row.get("base_ir_hash")
            need(
                base is None or is_hex64(base),
                f"{where}: commit {seq} base_ir_hash is invalid",
            )
            if active is not None:
                need(
                    base is not None,
                    f"{where}: commit {seq} does not name its base program",
                )
            need(is_u64(row.get("tick")), f"{where}: commit {seq} tick is invalid")
            need(
                is_u64(row.get("probation_ticks")),
                f"{where}: commit {seq} probation is invalid",
            )
            need(
                is_u64(row.get("discarded_ticks")),
                f"{where}: commit {seq} discarded is invalid",
            )
            need(
                isinstance(row.get("migrated"), bool),
                f"{where}: commit {seq} migrated is invalid",
            )
            need(
                isinstance(row.get("note"), str),
                f"{where}: commit {seq} note is invalid",
            )
            _grant_list(row.get("grants"), f"{where}: commit {seq}")
            bound = row.get("checkpoint")
            need(
                bound is None
                or (
                    isinstance(bound, dict)
                    and is_u64(bound.get("bytes"))
                    and bound["bytes"] > 0
                ),
                f"{where}: commit {seq} checkpoint reference is invalid",
            )
            need(row["tick"] >= last_commit_tick, f"{where}: commit ticks decrease")
            rows.append(row)
            commits[seq] = row
            active = seq
            last_gen = generation
            last_commit_tick = row["tick"]
        elif kind == "checkpoint":
            commit_id = row.get("commit")
            need(
                commit_id in commits,
                f"{where}: checkpoint {seq} names an unknown commit",
            )
            need(
                row.get("gen") == commits[commit_id]["gen"],
                f"{where}: checkpoint {seq} generation differs from its commit",
            )
            need(seq > commit_id, f"{where}: checkpoint {seq} precedes its commit")
            need(is_u64(row.get("tick")), f"{where}: checkpoint {seq} tick is invalid")
            need(
                is_u64(row.get("bytes")) and row["bytes"] > 0,
                f"{where}: checkpoint {seq} bytes are invalid",
            )
            need(
                row.get("reason") in CHECKPOINT_REASONS,
                f"{where}: checkpoint {seq} has an unknown reason",
            )
            rows.append(row)
            checkpoints.append(row)
        elif kind == "reserve":
            need(
                is_u64(row.get("gen")) and row["gen"] > 0,
                f"{where}: reserve {seq} generation is invalid",
            )
            rows.append(row)
        elif kind in {"attempt", "exec", "fault"}:
            rows.append(row)
        else:
            fail(f"{where}: unknown journal record type {kind!r}")
        previous_seq = seq
    return JournalView(rows, commits, checkpoints)


class LedgerView:
    def __init__(self, rows, events):
        self.rows = rows
        self.events = events


def _parse_ledger(raw, where, allow_torn):
    lines = _split_complete(raw, where, allow_torn)
    rows, events = [], []
    for index, line in enumerate(lines, 1):
        match = re.search(r',"([0-9a-f]{64})"\]$', line)
        need(match is not None, f"{where}: row {index} is not [seq,event,digest]")
        prefix = line[: match.start()]
        need(
            sha256_hex((prefix + "]").encode("utf-8")) == match.group(1),
            f"{where}: row {index} digest does not cover its bytes",
        )
        try:
            pair = strict_loads(prefix + "]")
        except (ValueError, NotStrict) as error:
            fail(f"{where}: row {index} is invalid JSON: {error}")
        need(
            isinstance(pair, list) and len(pair) == 2 and pair[0] == index,
            f"{where}: row {index} has the wrong sequence number",
        )
        event = pair[1]
        need(isinstance(event, dict), f"{where}: row {index} event is not an object")
        need(
            event.get("op") in LEDGER_OPS, f"{where}: row {index} has an unknown event"
        )
        rows.append(pair)
        events.append(event)
    return LedgerView(rows, events)


def _reply(value, where):
    """Return ("result"|"error", object) for a bare reply or a CLI envelope."""
    need(isinstance(value, dict), f"{where}: reply is not an object")
    if "ok" in value:
        if value["ok"] is False:
            value = value.get("error")
        else:
            need(value["ok"] is True, f"{where}: malformed ok field")
            value = value.get("result")
    need(isinstance(value, dict), f"{where}: reply has no object result")
    if "error" in value and "status" not in value:
        return "error", value["error"]
    if "code" in value and "message" in value and "status" not in value:
        return "error", value
    return "result", value


def _error(value, where):
    kind, obj = _reply(value, where)
    need(kind == "error", f"{where}: expected an error reply")
    need(isinstance(obj, dict), f"{where}: error is not an object")
    need(is_name(obj.get("code")), f"{where}: error code is missing")
    need(
        isinstance(obj.get("details", {}), dict),
        f"{where}: error details are not an object",
    )
    return obj


def _receipt(value, where):
    kind, obj = _reply(value, where)
    need(kind == "result", f"{where}: expected a receipt, got {obj!r}")
    return _receipt_object(obj, where)


def _receipt_object(obj, where):
    need(isinstance(obj, dict), f"{where}: receipt is not an object")
    need(is_hex64(obj.get("proposal_id")), f"{where}: receipt proposal_id is invalid")
    need(obj.get("status") in RECEIPT_STATUSES, f"{where}: receipt status is invalid")
    if obj["status"] == "committed":
        need(
            is_u64(obj.get("commit_id")) and is_u64(obj.get("generation")),
            f"{where}: committed receipt lacks commit_id/generation",
        )
    return obj


def _check_boots(transcript, expectations, case):
    boots = transcript.get("boots")
    need(
        isinstance(boots, list) and len(boots) >= 2,
        "transcript needs a seed boot and at least one reopened boot",
    )
    seen = set()
    base = None
    for index, boot in enumerate(boots):
        where = f"boot [{index}]"
        need(isinstance(boot, dict), f"{where}: not an object")
        for key in ("role", "id", "store_uuid", "disk", "host", "uids", "shutdown"):
            need(key in boot, f"{where}: missing {key}")
        expected_role = "seed" if index == 0 else "reopen"
        need(boot["role"] == expected_role, f"{where}: role must be {expected_role}")
        need(
            is_name(boot["id"]) and boot["id"] not in seen,
            f"{where}: boot id is empty or reuses a previous boot id",
        )
        seen.add(boot["id"])
        for key in ("store_uuid", "disk", "host"):
            need(is_name(boot[key]), f"{where}: {key} is empty")
        uids = boot["uids"]
        need(
            isinstance(uids, dict) and set(uids) == {"operator", "agent"},
            f"{where}: uids must name exactly operator and agent",
        )
        need(
            all(is_u64(uid) and uid != 0 for uid in uids.values()),
            f"{where}: both principals must be non-root",
        )
        need(
            uids["operator"] != uids["agent"],
            f"{where}: the two principals must differ",
        )
        need(
            boot["shutdown"] in {"orderly", "cut", "running"},
            f"{where}: shutdown is not orderly, cut or running",
        )
        if base is None:
            base = boot
        else:
            need(
                boot["store_uuid"] == base["store_uuid"],
                f"{where}: another store filesystem UUID was observed",
            )
            need(
                boot["disk"] == base["disk"],
                f"{where}: the reopened guest used another disk",
            )
            need(
                boot["host"] == base["host"],
                f"{where}: the selected host/profile changed across boots",
            )
            need(
                boot["uids"] == base["uids"],
                f"{where}: the principals changed across boots",
            )
    cuts = [boot for boot in boots if boot["shutdown"] == "cut"]
    if case["cut"]:
        need(
            len(cuts) == 1 and cuts[0] is not boots[-1],
            "an unclean case needs exactly one externally cut boot before the reopen",
        )
    else:
        need(not cuts, "an orderly case must not contain an externally cut boot")
        need(
            boots[0]["shutdown"] == "orderly",
            "the seed boot was not shut down in an orderly way",
        )
    return boots


def _ordered_commits(view):
    return [view.commits[seq] for seq in sorted(view.commits)]


def _root_commit(view):
    roots = [row for row in view.commits.values() if row.get("parent") is None]
    need(len(roots) == 1, "cell journal has no single root commit")
    commits = _ordered_commits(view)
    need(commits[0] is roots[0], "cell journal contains commits before its root")
    need(roots[0]["transition"] == "start", "the root commit is not a start transition")
    return roots[0]


def _note(proposal_id):
    return "managed:" + proposal_id


def _commits_with_note(view, note):
    return [row for row in _ordered_commits(view) if row["note"] == note]


def _submitted_intents(ledger):
    intents = {}
    for event in ledger.events:
        if event["op"] != "agent_submit":
            continue
        intent = event.get("intent")
        need(
            isinstance(intent, dict),
            "control ledger agent_submit lacks an intent object",
        )
        pid = intent.get("proposal_id")
        need(is_hex64(pid), "control ledger intent has an invalid proposal id")
        need(
            pid not in intents,
            "control ledger records the same proposal more than once",
        )
        intents[pid] = intent
    return intents


def _validate_intent(
    intent, role, expectations, base_commit, base_ir, base_state, where
):
    source = expectations.source(role, base_ir, base_state)
    checked = intent.get("checked")
    need(
        intent.get("source_hash") == sha256_hex(source.encode("utf-8")),
        f"{where}: intent does not bind the exact prepared source",
    )
    need(
        intent.get("nonce") == expectations.nonce(role),
        f"{where}: intent does not carry the exact fixture nonce",
    )
    need(
        intent.get("base_commit") == base_commit,
        f"{where}: intent base commit does not match the expected parent role",
    )
    need(
        intent.get("base_ir_hash") == base_ir,
        f"{where}: intent base program does not match the expected parent role",
    )
    need(isinstance(checked, dict), f"{where}: intent lacks the checked candidate")
    need(is_hex64(checked.get("ir_hash")), f"{where}: candidate ir_hash is invalid")
    need(
        isinstance(checked.get("added_caps"), list),
        f"{where}: added_caps is not an array",
    )
    _grant_list(checked["added_caps"], f"{where}: added_caps")
    expected_caps = expectations.role_doc(role)["added_caps"]
    need(
        checked["added_caps"] == expected_caps,
        f"{where}: candidate capability delta is not the prepared one",
    )
    return checked["ir_hash"]


def _match_checkpoint(observation, views, boot_ids, used, expectations):
    where = f"checkpoint on {observation.get('boot')}"
    kind, reply = _reply(observation.get("reply"), where)
    need(kind == "result", f"{where}: checkpoint was not acknowledged: {reply!r}")
    need(is_name(reply.get("path")), f"{where}: acknowledged path is missing")
    need(
        is_u64(reply.get("bytes")) and reply["bytes"] > 0,
        f"{where}: acknowledged byte count is invalid",
    )
    need(is_u64(reply.get("tick")), f"{where}: acknowledged tick is invalid")
    name = reply["path"].rsplit("/", 1)[-1]
    boot = observation.get("boot")
    need(boot in boot_ids, f"{where}: observation names an unknown boot")
    journal = views[boot][0]
    for row in journal.checkpoints:
        key = (boot, row["seq"])
        if key in used or row["reason"] != expectations.doc["checkpoint"]["reason"]:
            continue
        if (
            row["bytes"] == reply["bytes"]
            and row["tick"] == reply["tick"]
            and name == f"{row['seq']}.zornstate"
        ):
            need(
                row["tick"] >= journal.commits[row["commit"]]["tick"],
                f"{where}: checkpoint tick precedes its commit tick",
            )
            used.add(key)
            return row
    fail(f"{where}: no independent journal row matches the acknowledged checkpoint")


def verify(transcript, expectations=None):
    """Validate one controller transcript. Returns a JSON-ready report or raises Rejection."""
    expectations = expectations or Expectations.load()
    need(isinstance(transcript, dict), "transcript is not an object")
    case_name = transcript.get("case")
    need(isinstance(case_name, str), "transcript does not name a case")
    case = expectations.case(case_name)
    boots = _check_boots(transcript, expectations, case)
    boot_ids = [boot["id"] for boot in boots]
    journals = transcript.get("journals")
    need(isinstance(journals, dict), "transcript lacks journals")
    need(set(journals) == set(boot_ids), "journals do not match the recorded boot ids")

    views = {}
    for boot in boots:
        capture = journals[boot["id"]]
        need(
            isinstance(capture, dict) and {"cell", "control"} <= set(capture),
            f"boot {boot['id']}: journal capture lacks cell/control",
        )
        allow_torn = boot["shutdown"] == "cut"
        views[boot["id"]] = (
            _parse_journal(
                capture["cell"], f"boot {boot['id']} cell journal", allow_torn
            ),
            _parse_ledger(
                capture["control"], f"boot {boot['id']} control ledger", allow_torn
            ),
        )

    for previous, following in zip(boots, boots[1:]):
        old_journal, old_ledger = views[previous["id"]]
        new_journal, new_ledger = views[following["id"]]
        need(
            new_journal.rows[: len(old_journal.rows)] == old_journal.rows,
            f"boot {following['id']}: the surviving cell journal is not the previous complete prefix",
        )
        need(
            new_ledger.rows[: len(old_ledger.rows)] == old_ledger.rows,
            f"boot {following['id']}: the surviving control ledger is not the previous complete prefix",
        )

    final_journal, final_ledger = views[boot_ids[-1]]
    root = _root_commit(final_journal)
    seed = expectations.seed
    seed_grants = _grant_list(seed["grants"], "fixture seed")
    need(
        list(expectations.doc["repair"]["old_layout"]) == seed["layout"],
        "fixture repair does not declare the seed's explicit old layout",
    )
    need(
        root["grants"] == seed_grants,
        "root commit grants differ from the capability-free seed",
    )
    need(root["ir_hash"] is not None, "root commit has no program hash")

    events = final_ledger.events
    need(
        events and events[0]["op"] == "operator_bootstrap",
        "control ledger does not start with the managed identity",
    )
    identity = events[0].get("identity")
    need(isinstance(identity, dict), "managed identity is not an object")
    need(
        identity.get("cell") == expectations.cell, "managed identity names another cell"
    )
    need(
        identity.get("seed_hash") == root["ir_hash"],
        "managed identity seed hash differs from the root commit program hash",
    )
    need(
        _grant_list(identity.get("seed_grants"), "managed identity") == seed_grants,
        "managed identity seed grants differ from the fixture",
    )
    need(
        sum(event["op"] == "operator_bootstrap" for event in events) == 1,
        "control ledger has more than one managed identity",
    )
    roots = [event for event in events if event["op"] == "supervisor_root"]
    need(
        len(roots) == 1 and roots[0].get("commit_id") == root["seq"],
        "control ledger does not bind the root commit",
    )

    repair_id = expectations.proposal_id(
        "repair", root["seq"], root["ir_hash"], root["state_type_hash"]
    )
    repair_commits = _commits_with_note(final_journal, _note(repair_id))
    repair = repair_commits[0] if repair_commits else None
    cap_base = repair if repair else root
    capability_id = expectations.proposal_id(
        "capability", cap_base["seq"], cap_base["ir_hash"], cap_base["state_type_hash"]
    )
    unsent_id = expectations.proposal_id(
        "unsent", root["seq"], root["ir_hash"], root["state_type_hash"]
    )
    cap_commits = _commits_with_note(final_journal, _note(capability_id))
    capability = cap_commits[0] if cap_commits else None

    if case["repair"] == "committed":
        need(
            repair,
            "repair: the acknowledged commit is missing from the surviving journal",
        )
        need(
            len(repair_commits) == 1,
            "repair: the same-IR repair is published more than once",
        )
        need(
            repair["ir_hash"] == root["ir_hash"],
            "repair: the commit changed the program hash; this is not a same-IR repair",
        )
        need(
            repair["state_type_hash"] == root["state_type_hash"],
            "repair: the commit changed the state layout",
        )
        need(
            repair["base_ir_hash"] == root["ir_hash"],
            "repair: the commit does not name the root program as its base",
        )
        need(
            repair["parent"] == root["seq"],
            "repair: the commit parent is not the root commit",
        )
        need(repair["transition"] == "patch", "repair: the commit is not a patch")
        need(
            repair["grants"] == seed_grants,
            "repair: the commit changed the granted capabilities",
        )
    else:
        need(not repair, "repair: a commit exists although no repair was acknowledged")

    if case["capability"] == "committed":
        need(
            capability,
            "capability: the acknowledged commit is missing from the journal",
        )
        need(len(cap_commits) == 1, "capability: the probe is published more than once")
        need(
            capability["parent"] == cap_base["seq"],
            "capability: the commit parent is not the repair occurrence",
        )
        need(
            capability["base_ir_hash"] == cap_base["ir_hash"],
            "capability: the commit does not name the expected base program",
        )
        need(
            capability["state_type_hash"] == root["state_type_hash"],
            "capability: the probe changed the state layout",
        )
        need(
            capability["grants"]
            == seed_grants + [expectations.doc["capability"]["cap"]],
            "capability: the commit grants are not exactly the scoped capability",
        )
    else:
        need(
            not capability, "capability: a commit exists although none was acknowledged"
        )

    for commit in _ordered_commits(final_journal):
        if commit["seq"] == root["seq"]:
            continue
        needed_note = commit["note"]
        if needed_note == _note(repair_id):
            continue
        if needed_note == _note(capability_id):
            continue
        fail(
            f"journal contains an unexpected commit {commit['seq']} with note {needed_note!r}"
        )

    for commit in _ordered_commits(final_journal):
        if (
            expectations.doc["capability"]["cap"] in commit["grants"]
            and commit is not capability
        ):
            fail(
                "journal grants the scoped capability outside the acknowledged probe commit"
            )

    intents = _submitted_intents(final_ledger)
    known_ids = {repair_id, capability_id, unsent_id}
    for pid, intent in intents.items():
        need(pid in known_ids, "control ledger records an unknown proposal")
        if pid == repair_id:
            candidate = _validate_intent(
                intent,
                "repair",
                expectations,
                root["seq"],
                root["ir_hash"],
                root["state_type_hash"],
                "repair intent",
            )
            need(
                candidate == root["ir_hash"],
                "repair: the prepared proposal changed the program hash",
            )
        elif pid == capability_id:
            candidate = _validate_intent(
                intent,
                "capability",
                expectations,
                cap_base["seq"],
                cap_base["ir_hash"],
                cap_base["state_type_hash"],
                "capability intent",
            )
            if capability:
                need(
                    capability["ir_hash"] == candidate,
                    "capability: the journal commit does not match the checked candidate",
                )
        else:
            _validate_intent(
                intent,
                "unsent",
                expectations,
                root["seq"],
                root["ir_hash"],
                root["state_type_hash"],
                "unsent intent",
            )
    if repair:
        need(repair_id in intents, "repair: no durable proposal record survives")
    if case["repair"] == "none":
        need(
            repair_id not in intents,
            "repair: a proposal record exists although none was sent",
        )
    if case["capability"] in {"pending", "committed"}:
        need(
            capability_id in intents, "capability: no durable proposal record survives"
        )
    if case["capability"] == "none":
        need(
            capability_id not in intents,
            "capability: a proposal record exists although none was submitted",
        )

    approvals = [event for event in events if event["op"] == "operator_approve"]
    need(
        all(event.get("id") == capability_id for event in approvals),
        "operator approved an unknown proposal",
    )
    if case["capability"] == "committed":
        need(
            len(approvals) == 1,
            "capability: a commit exists without an operator approval",
        )
    else:
        need(
            not approvals,
            "operator approval exists although no capability commit was acknowledged",
        )
    need(
        not any(event["op"] == "operator_deny" for event in events),
        "control ledger denies a proposal but the transcript claims a commit or pending state",
    )

    finishes = []
    for event in events:
        if event["op"] == "supervisor_finish":
            finishes.append(
                _receipt_object(event.get("receipt"), "control ledger finish")
            )
    for receipt in finishes:
        need(
            receipt["proposal_id"] in {repair_id, capability_id},
            "control ledger finishes an unknown proposal",
        )
        if receipt["status"] == "committed":
            commit = repair if receipt["proposal_id"] == repair_id else capability
            need(
                commit is not None,
                "control ledger acknowledges a commit that is absent from the journal",
            )
            need(
                receipt["commit_id"] == commit["seq"]
                and receipt["generation"] == commit["gen"],
                "control ledger receipt does not name the journal occurrence",
            )

    repair_finishes = [r for r in finishes if r["proposal_id"] == repair_id]
    if case["repair"] == "committed" and not case["repair_reply_lost"]:
        need(
            len(repair_finishes) == 1 and repair_finishes[0]["status"] == "committed",
            "repair: the acknowledged commit was not recorded by the supervisor",
        )
    if case["capability"] == "committed":
        cap_finishes = [r for r in finishes if r["proposal_id"] == capability_id]
        need(
            len(cap_finishes) == 1 and cap_finishes[0]["status"] == "committed",
            "capability: the approved commit was not recorded by the supervisor",
        )
    if case["capability"] in {"pending", "none"}:
        need(
            not any(r["proposal_id"] == capability_id for r in finishes),
            "capability: a terminal outcome exists although the proposal stayed pending",
        )

    used_checkpoints = set()
    acked = []
    acked_boots = []
    for observation in transcript.get("observations", []):
        if isinstance(observation, dict) and observation.get("op") == "checkpoint":
            acked.append(
                _match_checkpoint(
                    observation, views, boot_ids, used_checkpoints, expectations
                )
            )
            acked_boots.append(observation.get("boot"))
    if case["checkpoint"]:
        need(acked, "the case requires an acknowledged operator checkpoint")
        need(
            any(boot != boot_ids[-1] for boot in acked_boots),
            "the acknowledged checkpoint was not taken before the cold boot",
        )
        need(
            any(
                row["reason"] == expectations.doc["checkpoint"]["reason"]
                for row in acked
            ),
            "the acknowledged checkpoint is not an explicit operator request",
        )
        if repair:
            need(
                all(row["commit"] >= repair["seq"] for row in acked),
                "the acknowledged checkpoint predates the repair commit",
            )
    acked_tick = max((row["tick"] for row in acked), default=None)

    last_boot = boot_ids[-1]
    head = final_journal.head()
    need(
        head["grants"] == _grant_list(case["grants"], "case"),
        "the recovered head grants do not match the case outcome",
    )

    submitted = set()
    final_queries = {}
    marker_trace = []
    last_state = None
    seen_unknown_before_submit = False
    last_inspect = None
    observations = transcript.get("observations")
    need(
        isinstance(observations, list) and observations,
        "transcript has no observations",
    )

    def role_id(role, where):
        if role == "repair":
            return repair_id
        if role == "capability":
            return capability_id
        if role == "unsent":
            need(
                case["unsent"], f"{where}: an unsent proposal is not part of this case"
            )
            return unsent_id
        fail(f"{where}: unknown proposal role {role!r}")

    for index, observation in enumerate(observations):
        where = f"observation [{index}]"
        need(isinstance(observation, dict), f"{where}: not an object")
        op = observation.get("op")
        need(op in SELECTION_OPS, f"{where}: unknown observation op {op!r}")
        boot = observation.get("boot")
        need(boot in views, f"{where}: names an unknown boot")
        journal, ledger = views[boot]
        if op == "inspect":
            kind, reply = _reply(observation.get("reply"), where)
            need(kind == "result", f"{where}: inspect failed: {reply!r}")
            need(
                reply.get("cell") == expectations.cell,
                f"{where}: inspect names another cell",
            )
            need(reply.get("status") == "ready", f"{where}: inspect is not ready")
            commit = journal.commits.get(reply.get("commit_id"))
            need(
                commit is not None,
                f"{where}: inspect names a commit absent from the journal",
            )
            need(
                reply.get("ir_hash") == commit["ir_hash"],
                f"{where}: inspect program hash differs from the journal commit",
            )
            need(
                reply.get("state_type_hash") == commit["state_type_hash"],
                f"{where}: inspect state type differs from the journal commit",
            )
            need(
                _grant_list(reply.get("granted"), f"{where}: inspect")
                == commit["grants"],
                f"{where}: inspect grants differ from the journal commit",
            )
            if "host_status" in reply:
                need(reply["host_status"] == "running", f"{where}: host is not running")
            if boot == last_boot:
                need(
                    commit["seq"] == head["seq"],
                    f"{where}: the reopened service did not recover the surviving head",
                )
                need(
                    commit["grants"] == _grant_list(case["grants"], "case"),
                    f"{where}: recovered grants do not match the case outcome",
                )
                if case["checkpoint"]:
                    restored = reply.get("restored_tick")
                    need(
                        is_u64(restored),
                        f"{where}: a checkpointed reopen does not report restored_tick",
                    )
                    need(
                        restored >= acked_tick,
                        f"{where}: restored tick rewinds before the acknowledged checkpoint",
                    )
                last_inspect = reply
        elif op == "source":
            kind, reply = _reply(observation.get("reply"), where)
            need(kind == "result", f"{where}: source failed: {reply!r}")
            commit = journal.commits.get(reply.get("commit_id"))
            need(
                commit is not None,
                f"{where}: source names a commit absent from the journal",
            )
            need(
                reply.get("ir_hash") == commit["ir_hash"],
                f"{where}: source program hash differs from the journal commit",
            )
            text = reply.get("text")
            need(isinstance(text, str) and text, f"{where}: source text is empty")
            if commit["seq"] == root["seq"]:
                need(
                    text == expectations.source("seed"),
                    f"{where}: the root source is not the fixture seed",
                )
            if boot == last_boot:
                need(
                    commit["seq"] == head["seq"],
                    f"{where}: source did not come from the recovered head",
                )
                if commit["seq"] == root["seq"]:
                    need(
                        text == expectations.source("seed"),
                        f"{where}: the reopened root source was not the seed source",
                    )
                else:
                    # A same-IR repair changes the artifact, not the program source: the merge
                    # keeps the base source, so only a different program must explain a change.
                    if commit["ir_hash"] != root["ir_hash"]:
                        need(
                            text != expectations.source("seed"),
                            f"{where}: the recovered source was reinitialized to the seed",
                        )
                    if commit is capability:
                        need(
                            "zorn_log_i64" in text,
                            f"{where}: the recovered capability source lacks its declaration",
                        )
        elif op == "state":
            kind, reply = _reply(observation.get("reply"), where)
            need(kind == "result", f"{where}: state failed: {reply!r}")
            need(
                reply.get("type") == expectations.type_name,
                f"{where}: state names another type",
            )
            need(
                isinstance(reply.get("value"), dict),
                f"{where}: state value is not an object",
            )
            need(not reply.get("truncated"), f"{where}: state was truncated")
            value = reply["value"]
            need(
                set(value) == set(seed["layout"]),
                f"{where}: state layout differs from the seed",
            )
            need(is_u64(value.get("marker")), f"{where}: marker is not an integer")
            need(
                value.get("step_size") == seed["step_size"],
                f"{where}: step_size changed; the step is no longer inert",
            )
            allowed = {seed["marker"]}
            if repair:
                allowed.add(expectations.doc["repair"]["marker"])
            need(
                value["marker"] in allowed,
                f"{where}: marker {value['marker']} is not a permitted state "
                f"(repair reinitialized or applied twice)",
            )
            expected_hash = (
                head["state_type_hash"]
                if boot == last_boot
                else root["state_type_hash"]
            )
            need(
                reply.get("type_hash") == expected_hash,
                f"{where}: state type hash differs from the journal",
            )
            marker_trace.append(value["marker"])
            if boot == last_boot:
                need(
                    value["marker"] == case["marker"],
                    f"{where}: recovered marker {value['marker']} != {case['marker']} "
                    f"(the old state was reinitialized)",
                )
                last_state = value
        elif op in {"verify", "submit", "proposal", "review", "decision"}:
            role = observation.get("proposal")
            need(isinstance(role, str), f"{where}: {op} lacks a proposal role")
            pid = role_id(role, where)
            if op == "verify":
                kind, reply = _reply(observation.get("reply"), where)
                need(kind == "result", f"{where}: verify failed: {reply!r}")
                expected_caps = expectations.role_doc(role)["added_caps"]
                need(
                    reply.get("added_caps") == expected_caps,
                    f"{where}: verify reports the wrong capability delta",
                )
                if role == "repair":
                    need(
                        reply.get("ir_hash") == root["ir_hash"],
                        f"{where}: the repair candidate is not the same program",
                    )
                else:
                    need(
                        pid in intents
                        and reply.get("ir_hash") == intents[pid]["checked"]["ir_hash"],
                        f"{where}: the verified candidate does not match the intent",
                    )
            elif op == "submit":
                need(
                    role not in submitted,
                    f"{where}: {role} was submitted more than once",
                )
                need(role != "unsent", f"{where}: a never-sent proposal was submitted")
                need(
                    pid in intents,
                    f"{where}: submit observation has no durable proposal record",
                )
                if case["repair_reply_lost"] and role == "repair":
                    error = _error(observation.get("reply"), where)
                    need(
                        error["code"] == "E_TRANSPORT",
                        f"{where}: a lost reply must be E_TRANSPORT, not {error['code']}",
                    )
                    need(
                        error.get("details", {}).get("proposal_id") == pid,
                        f"{where}: a lost reply must carry the proposal id",
                    )
                else:
                    receipt = _receipt(observation.get("reply"), where)
                    need(
                        receipt["proposal_id"] == pid,
                        f"{where}: submit receipt names another proposal",
                    )
                    expected = "committed" if role == "repair" else "pending"
                    need(
                        receipt["status"] == expected,
                        f"{where}: submit returned {receipt['status']}, expected {expected}",
                    )
                    if receipt["status"] == "committed":
                        commit = journal.commits.get(receipt["commit_id"])
                        need(
                            commit is not None,
                            f"{where}: submit receipt names no journal commit",
                        )
                        need(
                            commit["note"] == _note(pid),
                            f"{where}: submit receipt names another proposal's commit",
                        )
                submitted.add(role)
            elif op == "proposal":
                kind, reply = _reply(observation.get("reply"), where)
                if kind == "error":
                    need(
                        reply.get("code") == "E_BAD_REQUEST"
                        and reply.get("details", {}).get("reason")
                        == "unknown_proposal",
                        f"{where}: only unknown_proposal may be an error query",
                    )
                    need(
                        role not in submitted,
                        f"{where}: a proposal was queried as unknown after it was submitted",
                    )
                    if case["unsent"]:
                        need(
                            pid not in intents,
                            f"{where}: a never-sent proposal has a durable record",
                        )
                    else:
                        seen_unknown_before_submit = True
                    if boot == last_boot:
                        need(
                            final_queries.get(role, "unknown") == "unknown",
                            f"{where}: final proposal queries disagree",
                        )
                        final_queries[role] = "unknown"
                else:
                    receipt = _receipt_object(reply, where)
                    need(
                        receipt["proposal_id"] == pid,
                        f"{where}: receipt names another proposal",
                    )
                    if receipt["status"] == "committed":
                        commit = journal.commits.get(receipt["commit_id"])
                        need(
                            commit is not None,
                            f"{where}: committed receipt without a journal commit",
                        )
                        need(
                            commit["note"] == _note(pid),
                            f"{where}: receipt commit is not this proposal's occurrence",
                        )
                        need(
                            commit["gen"] == receipt["generation"],
                            f"{where}: receipt generation differs from the journal commit",
                        )
                    if boot == last_boot:
                        need(
                            final_queries.get(role, receipt["status"])
                            == receipt["status"],
                            f"{where}: final proposal queries disagree",
                        )
                        final_queries[role] = receipt["status"]
            elif op == "review":
                kind, reply = _reply(observation.get("reply"), where)
                need(kind == "result", f"{where}: review failed: {reply!r}")
                need(pid in intents, f"{where}: review exists without a durable intent")
                base_row = final_journal.commits.get(intents[pid]["base_commit"])
                need(
                    base_row is not None,
                    f"{where}: the durable intent has no base commit",
                )
                prepared = expectations.source(
                    role, intents[pid]["base_ir_hash"], base_row["state_type_hash"]
                )
                need(
                    reply.get("source") == prepared,
                    f"{where}: review does not show the exact prepared source",
                )
                need(
                    reply.get("cell") == expectations.cell,
                    f"{where}: review names another cell",
                )
                need(
                    reply.get("added_caps")
                    == expectations.role_doc(role)["added_caps"],
                    f"{where}: review reports the wrong capability delta",
                )
                need(
                    reply.get("base_commit") == intents[pid]["base_commit"]
                    and reply.get("base_ir_hash") == intents[pid]["base_ir_hash"],
                    f"{where}: review base differs from the durable intent",
                )
                need(
                    reply.get("candidate_ir_hash")
                    == intents[pid]["checked"]["ir_hash"],
                    f"{where}: review candidate differs from the durable intent",
                )
            else:  # decision
                decision = observation.get("decision")
                need(decision in {"approved", "denied"}, f"{where}: unknown decision")
                event = (
                    "operator_approve" if decision == "approved" else "operator_deny"
                )
                need(
                    any(e["op"] == event and e.get("id") == pid for e in ledger.events),
                    f"{where}: no durable operator {decision} record exists",
                )
        else:  # checkpoint, already matched above
            need(
                boot != last_boot or not case["checkpoint"],
                f"{where}: unexpected checkpoint placement",
            )

    need(
        last_inspect is not None,
        "no inspect observation was taken on the reopened boot",
    )
    need(last_state is not None, "no state observation was taken on the reopened boot")
    need(
        marker_trace == sorted(marker_trace),
        "the marker decreased in the observations (state was reinitialized or rewound)",
    )
    if repair:
        need(
            seed["marker"] in marker_trace
            and expectations.doc["repair"]["marker"] in marker_trace,
            "the +1 repair is not shown before and after (marker 41 -> 42)",
        )
    else:
        need(
            all(marker == seed["marker"] for marker in marker_trace),
            "a marker advanced although no repair was acknowledged",
        )

    if case["repair"] == "committed":
        need(
            final_queries.get("repair") == "committed",
            "the reopened service does not report the repair as committed",
        )
        need(
            "repair" in submitted,
            "the transcript does not record the repair submission or its lost reply",
        )
    if case["capability"] == "committed":
        need(
            final_queries.get("capability") == "committed",
            "the reopened service does not report the approved capability commit",
        )
        need(
            "capability" in submitted,
            "the transcript does not record the capability submission",
        )
    elif case["capability"] == "pending":
        need(
            final_queries.get("capability") == "pending",
            "the reopened service lost the durably pending capability proposal",
        )
        need(
            "capability" in submitted,
            "the transcript does not record the capability submission",
        )
    if case["unsent"]:
        need(
            final_queries.get("unsent") == "unknown",
            "a never-sent proposal did not stay unknown on lookup",
        )
        need(not submitted, "a never-sent case records a submission")
    if case["require_unknown_before_submit"]:
        need(
            seen_unknown_before_submit,
            "the case does not show that the proposal was unknown before submission",
        )

    return {
        "ok": True,
        "case": case_name,
        "boots": [
            {
                "id": boot["id"],
                "store_uuid": boot["store_uuid"],
                "uids": boot["uids"],
                "shutdown": boot["shutdown"],
            }
            for boot in boots
        ],
        "commit_ids": {
            "root": root["seq"],
            "repair": repair["seq"] if repair else None,
            "capability": capability["seq"] if capability else None,
        },
        "proposals": {
            "repair": repair_id,
            "capability": capability_id,
            "unsent": unsent_id,
        },
        "marker": case["marker"],
        "grants": case["grants"],
        "checkpoint_ticks": [row["tick"] for row in acked],
    }


# ---------------------------------------------------------------------------------------------
# Self-test: synthetic controller transcripts and the mutations the ticket requires rejecting.


def _ndjson(rows):
    return "".join(json.dumps(row, separators=(",", ":")) + "\n" for row in rows)


def _ledger_line(index, event):
    body = json.dumps([index, event], separators=(",", ":"), ensure_ascii=False)
    return body[:-1] + ',"' + sha256_hex(body.encode("utf-8")) + '"]'


def _commit(
    seq,
    gen,
    parent,
    transition,
    artifact,
    ir_hash,
    state_hash,
    base,
    tick,
    note,
    grants,
    migrated=False,
    probation=0,
    checkpoint=None,
):
    return {
        "seq": seq,
        "time": 1_760_000_000_000 + seq,
        "type": "commit",
        "transition": transition,
        "gen": gen,
        "parent": parent,
        "artifact": artifact,
        "ir_hash": ir_hash,
        "state_type_hash": state_hash,
        "base_ir_hash": base,
        "tick": tick,
        "probation_ticks": probation,
        "discarded_ticks": 0,
        "migrated": migrated,
        "note": note,
        "grants": grants,
        "checkpoint": checkpoint,
    }


def _checkpoint(seq, commit, gen, tick, size, reason="request"):
    return {
        "seq": seq,
        "time": 1_760_000_000_000 + seq,
        "type": "checkpoint",
        "commit": commit,
        "gen": gen,
        "tick": tick,
        "bytes": size,
        "reason": reason,
    }


def _reserve(seq, gen):
    return {"seq": seq, "time": 1_760_000_000_000 + seq, "type": "reserve", "gen": gen}


def _synthetic(case_name):
    exp = Expectations.load()
    case = exp.case(case_name)
    seed = exp.seed
    seed_source = exp.source("seed")
    h_root = sha256_hex(b"root-program")
    h_cap = sha256_hex(b"log-program")
    h_state = sha256_hex(b"MarkState")
    repair_source = exp.source("repair", h_root, h_state)
    cap_source = exp.source("capability", h_root, h_state)
    art = {
        "root": sha256_hex(b"root-artifact"),
        "repair": sha256_hex(b"repair-artifact"),
        "capability": sha256_hex(b"capability-artifact"),
    }
    seed_boot, reopen_boot = "boot-seed", "boot-reopen"
    store_uuid = "11111111-2222-3333-4444-555555555555"
    disk = "ext4-image:" + sha256_hex(b"disk-image")
    host = "x86_64-unknown-linux-gnu/glibc/zorn-host.profile"
    uids = {"operator": 1000, "agent": 100001}
    root_seq, repair_seq, cap_seq = 2, 4, 7
    repair_id = exp.proposal_id("repair", root_seq, h_root, h_state)
    cap_base = repair_seq if case["repair"] == "committed" else root_seq
    cap_id = exp.proposal_id("capability", cap_base, h_root, h_state)
    root = _commit(
        root_seq,
        1,
        None,
        "start",
        art["root"],
        h_root,
        h_state,
        None,
        0,
        "managed:root",
        [],
    )
    repair = None
    if case["repair"] == "committed":
        repair = _commit(
            repair_seq,
            3,
            root_seq,
            "patch",
            art["repair"],
            h_root,
            h_state,
            h_root,
            2,
            "managed:" + repair_id,
            [],
            migrated=True,
            probation=1,
        )
    capability = _commit(
        cap_seq,
        5,
        repair_seq,
        "patch",
        art["capability"],
        h_cap,
        h_state,
        h_root,
        3,
        "managed:" + cap_id,
        ["log"],
    )
    seed_rows = [_reserve(1, 1), root]
    if repair:
        seed_rows += [_reserve(3, 3), repair]
    if case["capability"] == "committed":
        seed_rows += [_reserve(6, 5), capability, _checkpoint(8, cap_seq, 5, 7, 233)]
        if not case["cut"]:
            seed_rows.append(_checkpoint(9, cap_seq, 5, 9, 233, "shutdown"))
    if case_name == "unclean_pending":
        seed_rows.append(_checkpoint(5, repair_seq, 3, 5, 211))
    if case["capability"] == "committed":
        restored = 7 if case["cut"] else 9
    else:
        restored = 5
    seed_tail = '{"seq":23,"type":"commit"' if case["cut"] else ""
    reopen_rows = list(seed_rows)
    if case["checkpoint"]:
        head = capability if case["capability"] == "committed" else repair
        reopen_rows.append(
            _checkpoint(
                len(seed_rows) + 10,
                head["seq"],
                head["gen"],
                restored + 1,
                240,
                "restart",
            )
        )

    ledger_events = [
        {
            "op": "operator_bootstrap",
            "identity": {"cell": exp.cell, "seed_hash": h_root, "seed_grants": []},
        },
        {"op": "supervisor_root", "commit_id": root_seq},
    ]
    if case["repair"] == "committed":
        ledger_events.append(
            {
                "op": "agent_submit",
                "intent": {
                    "proposal_id": repair_id,
                    "source_hash": sha256_hex(repair_source.encode()),
                    "nonce": exp.nonce("repair"),
                    "base_commit": root_seq,
                    "base_ir_hash": h_root,
                    "checked": {"ir_hash": h_root, "added_caps": []},
                },
            }
        )
        if not case["repair_reply_lost"]:
            ledger_events.append(
                {
                    "op": "supervisor_finish",
                    "receipt": {
                        "proposal_id": repair_id,
                        "status": "committed",
                        "commit_id": repair_seq,
                        "generation": 3,
                    },
                }
            )
    if case["capability"] in {"pending", "committed"}:
        ledger_events.append(
            {
                "op": "agent_submit",
                "intent": {
                    "proposal_id": cap_id,
                    "source_hash": sha256_hex(cap_source.encode()),
                    "nonce": exp.nonce("capability"),
                    "base_commit": repair_seq,
                    "base_ir_hash": h_root,
                    "checked": {"ir_hash": h_cap, "added_caps": ["log"]},
                },
            }
        )
    if case["capability"] == "committed":
        ledger_events.append({"op": "operator_approve", "id": cap_id})
        ledger_events.append(
            {
                "op": "supervisor_finish",
                "receipt": {
                    "proposal_id": cap_id,
                    "status": "committed",
                    "commit_id": cap_seq,
                    "generation": 5,
                },
            }
        )
    seed_ledger = "".join(
        _ledger_line(i + 1, event) + "\n" for i, event in enumerate(ledger_events)
    )
    if case["cut"]:
        seed_ledger += '{"seq":'
    reopen_ledger = "".join(
        _ledger_line(i + 1, event) + "\n" for i, event in enumerate(ledger_events)
    )

    repair_receipt = {
        "proposal_id": repair_id,
        "status": "committed",
        "commit_id": repair_seq,
        "generation": 3,
    }
    cap_pending = {"proposal_id": cap_id, "status": "pending"}
    cap_receipt = {
        "proposal_id": cap_id,
        "status": "committed",
        "commit_id": cap_seq,
        "generation": 5,
    }
    unknown = {
        "code": "E_BAD_REQUEST",
        "message": "unknown proposal",
        "details": {"reason": "unknown_proposal"},
    }
    lost = {
        "code": "E_TRANSPORT",
        "message": "the dispatch reply was lost",
        "details": {"proposal_id": repair_id},
    }

    base_inspect = lambda commit, granted: {
        "cell": exp.cell,
        "status": "ready",
        "host_status": "running",
        "commit_id": commit["seq"],
        "ir_hash": commit["ir_hash"],
        "state_type_hash": commit["state_type_hash"],
        "granted": granted,
    }
    state = lambda marker: {
        "type": exp.type_name,
        "type_hash": h_state,
        "value": {"marker": marker, "step_size": 1},
        "truncated": False,
    }
    observations = [
        {"boot": seed_boot, "op": "inspect", "reply": base_inspect(root, [])},
        {
            "boot": seed_boot,
            "op": "source",
            "reply": {"text": seed_source, "ir_hash": h_root, "commit_id": root_seq},
        },
        {"boot": seed_boot, "op": "state", "reply": state(seed["marker"])},
    ]
    if case["repair"] == "committed":
        observations += [
            {
                "boot": seed_boot,
                "op": "verify",
                "proposal": "repair",
                "reply": {"ir_hash": h_root, "added_caps": []},
            },
            {
                "boot": seed_boot,
                "op": "submit",
                "proposal": "repair",
                "reply": lost if case["repair_reply_lost"] else repair_receipt,
            },
            {"boot": seed_boot, "op": "inspect", "reply": base_inspect(repair, [])},
            {
                "boot": seed_boot,
                "op": "state",
                "reply": state(exp.doc["repair"]["marker"]),
            },
        ]
    if case["capability"] in {"pending", "committed"}:
        if case["require_unknown_before_submit"]:
            observations.append(
                {
                    "boot": seed_boot,
                    "op": "proposal",
                    "proposal": "capability",
                    "reply": unknown,
                }
            )
        observations += [
            {
                "boot": seed_boot,
                "op": "submit",
                "proposal": "capability",
                "reply": cap_pending,
            },
            {"boot": seed_boot, "op": "inspect", "reply": base_inspect(repair, [])},
        ]
        if case["capability"] == "committed":
            observations += [
                {
                    "boot": seed_boot,
                    "op": "decision",
                    "proposal": "capability",
                    "decision": "approved",
                },
                {
                    "boot": seed_boot,
                    "op": "proposal",
                    "proposal": "capability",
                    "reply": cap_receipt,
                },
                {
                    "boot": seed_boot,
                    "op": "checkpoint",
                    "reply": {
                        "path": "/store/cell/checkpoints/8.zornstate",
                        "bytes": 233,
                        "tick": 7,
                    },
                },
                {
                    "boot": seed_boot,
                    "op": "inspect",
                    "reply": base_inspect(capability, ["log"]),
                },
            ]
        elif case_name == "unclean_pending":
            observations.append(
                {
                    "boot": seed_boot,
                    "op": "checkpoint",
                    "reply": {
                        "path": "/store/cell/checkpoints/5.zornstate",
                        "bytes": 211,
                        "tick": 5,
                    },
                }
            )

    head = (
        capability
        if case["capability"] == "committed"
        else (repair if case["repair"] == "committed" else root)
    )
    if head is root:
        head_source = seed_source
    elif head is capability:
        head_source = (
            seed_source + '\nextern "C" fn zorn_log_i64(v: i64) caps [log] -> void;\n'
        )
    else:
        head_source = seed_source + "\n// state repair applied\n"
    reopen_inspect = base_inspect(head, case["grants"])
    if case["checkpoint"]:
        reopen_inspect["restored_tick"] = restored
    observations += [
        {"boot": reopen_boot, "op": "inspect", "reply": reopen_inspect},
        {
            "boot": reopen_boot,
            "op": "source",
            "reply": {
                "text": head_source,
                "ir_hash": head["ir_hash"],
                "commit_id": head["seq"],
            },
        },
        {"boot": reopen_boot, "op": "state", "reply": state(case["marker"])},
    ]
    if case["repair"] == "committed":
        observations.append(
            {
                "boot": reopen_boot,
                "op": "proposal",
                "proposal": "repair",
                "reply": repair_receipt,
            }
        )
    if case["capability"] == "committed":
        observations.append(
            {
                "boot": reopen_boot,
                "op": "proposal",
                "proposal": "capability",
                "reply": cap_receipt,
            }
        )
    elif case["capability"] == "pending":
        observations.append(
            {
                "boot": reopen_boot,
                "op": "proposal",
                "proposal": "capability",
                "reply": cap_pending,
            }
        )
    if case["unsent"]:
        observations.append(
            {
                "boot": reopen_boot,
                "op": "proposal",
                "proposal": "unsent",
                "reply": unknown,
            }
        )

    return {
        "case": case_name,
        "boots": [
            {
                "role": "seed",
                "id": seed_boot,
                "store_uuid": store_uuid,
                "disk": disk,
                "host": host,
                "uids": uids,
                "shutdown": "cut" if case["cut"] else "orderly",
            },
            {
                "role": "reopen",
                "id": reopen_boot,
                "store_uuid": store_uuid,
                "disk": disk,
                "host": host,
                "uids": uids,
                "shutdown": "orderly",
            },
        ],
        "journals": {
            seed_boot: {"cell": _ndjson(seed_rows) + seed_tail, "control": seed_ledger},
            reopen_boot: {"cell": _ndjson(reopen_rows), "control": reopen_ledger},
        },
        "observations": observations,
    }


def _journal_rows(transcript, boot):
    raw = transcript["journals"][boot]["cell"]
    parts = raw.split("\n")
    tail = parts.pop()
    return [json.loads(line) for line in parts if line], tail


def _set_journal_rows(transcript, boot, rows, tail=""):
    transcript["journals"][boot]["cell"] = _ndjson(rows) + tail


def _ledger_events(transcript, boot):
    raw = transcript["journals"][boot]["control"]
    parts = raw.split("\n")
    tail = parts.pop()
    events = []
    for line in parts:
        if not line:
            continue
        match = re.search(r',"[0-9a-f]{64}"\]$', line)
        events.append(json.loads(line[: match.start()] + "]")[1])
    return events, tail


def _set_ledger_events(transcript, boot, events, tail=""):
    transcript["journals"][boot]["control"] = (
        "".join(_ledger_line(i + 1, event) + "\n" for i, event in enumerate(events))
        + tail
    )


def _both_boots(transcript):
    return [boot["id"] for boot in transcript["boots"]]


def _self_test():
    accepted = []
    rejected = []
    checks = 0

    for case_name in (
        "clean",
        "unclean_pending",
        "unclean_approved",
        "unclean_lost_reply",
        "unclean_never_sent",
    ):
        report = verify(_synthetic(case_name))
        need(report["ok"], f"valid {case_name} transcript was not accepted")
        accepted.append(case_name)
        checks += 1

    def expect(name, transcript, needle):
        nonlocal checks
        checks += 1
        try:
            verify(transcript)
        except Rejection as error:
            message = str(error)
            need(
                needle.lower() in message.lower(),
                f"self-test {name}: rejection did not mention {needle!r}: {message}",
            )
            rejected.append({"mutation": name, "reason": message})
        else:
            fail(f"self-test {name}: transcript was accepted although it is invalid")

    # A second same-IR repair (and a marker that increments twice) must not pass.
    transcript = copy.deepcopy(_synthetic("unclean_pending"))
    reopen = transcript["boots"][-1]["id"]
    rows, _ = _journal_rows(transcript, reopen)
    repair_seq = next(
        row["seq"]
        for row in rows
        if row["type"] == "commit"
        and row["note"].startswith("managed:")
        and row["note"] != "managed:root"
    )
    last = rows[-1]
    rows.append(
        _commit(
            last["seq"] + 2,
            last.get("gen", 0) + 2,
            repair_seq,
            "patch",
            sha256_hex(b"second-repair"),
            sha256_hex(b"root-program"),
            sha256_hex(b"MarkState"),
            sha256_hex(b"root-program"),
            9,
            next(
                row["note"]
                for row in rows
                if row["type"] == "commit" and row["note"] != "managed:root"
            ),
            [],
            migrated=True,
            probation=1,
        )
    )
    _set_journal_rows(transcript, reopen, rows)
    for observation in transcript["observations"]:
        if observation["op"] == "state" and observation["boot"] == reopen:
            observation["reply"]["value"]["marker"] = 43
    expect("duplicate same-IR repair", transcript, "more than once")

    # A lost acknowledged commit: receipt and marker remain, the journal occurrence is gone.
    transcript = copy.deepcopy(_synthetic("unclean_pending"))
    repair_seq = 4
    for boot in _both_boots(transcript):
        rows, _ = _journal_rows(transcript, boot)
        rows = [
            row
            for row in rows
            if not (row["type"] == "commit" and row["seq"] == repair_seq)
        ]
        rows = [
            row
            for row in rows
            if not (row["type"] == "checkpoint" and row["commit"] == repair_seq)
        ]
        _set_journal_rows(transcript, boot, rows)
    transcript["observations"] = [
        obs for obs in transcript["observations"] if obs["op"] != "checkpoint"
    ]
    expect("lost acknowledged commit", transcript, "missing from the surviving journal")

    # An unapproved grant: the capability commit and receipt remain, the approval is gone.
    transcript = copy.deepcopy(_synthetic("clean"))
    for boot in _both_boots(transcript):
        events, _ = _ledger_events(transcript, boot)
        events = [event for event in events if event["op"] != "operator_approve"]
        _set_ledger_events(transcript, boot, events)
    expect("unapproved grant", transcript, "without an operator approval")

    # An approved decision acknowledged before the cut must survive it, with its commit.
    transcript = copy.deepcopy(_synthetic("unclean_approved"))
    for boot in _both_boots(transcript):
        rows, tail = _journal_rows(transcript, boot)
        rows = [
            row
            for row in rows
            if not (row["type"] in {"commit", "reserve"} and row["seq"] in {6, 7})
            and not (row["type"] == "checkpoint" and row["commit"] == 7)
        ]
        _set_journal_rows(transcript, boot, rows, tail)
        events, tail = _ledger_events(transcript, boot)
        events = [
            event
            for event in events
            if event["op"] != "operator_approve"
            and not (
                event["op"] == "supervisor_finish"
                and event["receipt"]["status"] == "committed"
                and event["receipt"]["commit_id"] == 7
            )
        ]
        _set_ledger_events(transcript, boot, events, tail)
    expect("approved decision lost across the cut", transcript, "missing from the journal")

    # Reinitialization of the old state on the cold boot.
    transcript = copy.deepcopy(_synthetic("clean"))
    for observation in transcript["observations"]:
        if observation["op"] == "state" and observation["boot"] == "boot-reopen":
            observation["reply"]["value"]["marker"] = 41
    expect("reinitialized old state", transcript, "reinitialized")

    # A same-IR repair head keeps the base program source (only the artifact changes).
    transcript = copy.deepcopy(_synthetic("unclean_pending"))
    for observation in transcript["observations"]:
        if observation["op"] == "source" and observation["boot"] == "boot-reopen":
            observation["reply"]["text"] = Expectations.load().source("seed")
    verify(transcript)
    checks += 1

    # A ledger row hashed without the tuple's closing bracket must be rejected.
    transcript = copy.deepcopy(_synthetic("unclean_pending"))
    boot = transcript["boots"][0]["id"]
    lines = transcript["journals"][boot]["control"].split("\n")
    match = re.search(r',"([0-9a-f]{64})"\]$', lines[0])
    prefix = lines[0][: match.start()]
    lines[0] = prefix + ',"' + sha256_hex(prefix.encode("utf-8")) + '"]'
    transcript["journals"][boot]["control"] = "\n".join(lines)
    expect("ledger row without the closing bracket", transcript, "digest")

    # Reuse of a previous boot id.
    transcript = copy.deepcopy(_synthetic("clean"))
    transcript["boots"][1]["id"] = transcript["boots"][0]["id"]
    transcript["journals"][transcript["boots"][0]["id"]] = transcript["journals"].pop(
        "boot-reopen"
    )
    for observation in transcript["observations"]:
        if observation["boot"] == "boot-reopen":
            observation["boot"] = transcript["boots"][0]["id"]
    expect("reused boot id", transcript, "boot id")

    # Another disk or store filesystem behind the reopened boot.
    transcript = copy.deepcopy(_synthetic("clean"))
    transcript["boots"][1]["store_uuid"] = "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee"
    expect("another disk", transcript, "filesystem uuid")

    # A lost reply whose commit is absent may not be reported as committed.
    transcript = copy.deepcopy(_synthetic("unclean_lost_reply"))
    for boot in _both_boots(transcript):
        rows, _ = _journal_rows(transcript, boot)
        rows = [
            row for row in rows if not (row["type"] == "commit" and row["seq"] == 4)
        ]
        _set_journal_rows(transcript, boot, rows)
    expect(
        "lost reply without a published commit",
        transcript,
        "missing from the surviving journal",
    )

    # Resubmission after a lost reply must not be accepted.
    transcript = copy.deepcopy(_synthetic("unclean_lost_reply"))
    lost = next(
        obs
        for obs in transcript["observations"]
        if obs["op"] == "submit" and obs["proposal"] == "repair"
    )
    pid = lost["reply"]["details"]["proposal_id"]
    transcript["observations"].append(
        {
            "boot": "boot-reopen",
            "op": "submit",
            "proposal": "repair",
            "reply": {
                "proposal_id": pid,
                "status": "committed",
                "commit_id": 4,
                "generation": 3,
            },
        }
    )
    expect("resubmission after a lost reply", transcript, "submitted more than once")

    # The acknowledged checkpoint must match its independent journal row.
    transcript = copy.deepcopy(_synthetic("clean"))
    for observation in transcript["observations"]:
        if observation["op"] == "checkpoint":
            observation["reply"]["bytes"] += 1
    expect("checkpoint reply without its journal row", transcript, "checkpoint")

    # A never-sent case may not smuggle in a submission observation without a durable record.
    transcript = copy.deepcopy(_synthetic("unclean_never_sent"))
    unsent_id = Expectations.load().proposal_id(
        "unsent", 2, sha256_hex(b"root-program"), sha256_hex(b"MarkState")
    )
    transcript["observations"].append(
        {
            "boot": "boot-reopen",
            "op": "submit",
            "proposal": "capability",
            "reply": {"proposal_id": unsent_id, "status": "pending"},
        }
    )
    expect("never-sent submission", transcript, "no durable proposal record")

    # The exact fixture nonce is bound by the durable intent.
    transcript = copy.deepcopy(_synthetic("unclean_pending"))
    for boot in _both_boots(transcript):
        events, _ = _ledger_events(transcript, boot)
        for event in events:
            if (
                event["op"] == "agent_submit"
                and event["intent"]["checked"]["added_caps"]
            ):
                event["intent"]["nonce"] = "00" * 16
        _set_ledger_events(transcript, boot, events)
    expect("substituted nonce", transcript, "nonce")

    report = {"ok": True, "accepted": accepted, "rejected": rejected, "checks": checks}
    return report


def main(argv=None):
    parser = argparse.ArgumentParser(description="Offline v0.6 cold-restart oracle")
    parser.add_argument(
        "--self-test",
        action="store_true",
        help="run synthetic acceptance and rejection cases without a VM",
    )
    parser.add_argument("--transcript", help="controller transcript JSON to verify")
    parser.add_argument(
        "--fixtures", help="fixtures directory (default: next to this script)"
    )
    args = parser.parse_args(argv)

    if args.self_test:
        try:
            report = _self_test()
        except Rejection as error:
            print(json.dumps({"ok": False, "error": str(error)}, indent=2))
            return 1
        print(json.dumps(report, indent=2))
        return 0
    if not args.transcript:
        parser.error("choose --self-test or --transcript FILE")
    expectations = Expectations.load(
        (Path(args.fixtures) if args.fixtures else FIXTURES) / "expectations.json"
    )
    transcript = strict_loads(Path(args.transcript).read_text(encoding="utf-8"))
    try:
        report = verify(transcript, expectations)
    except Rejection as error:
        print(json.dumps({"ok": False, "error": str(error)}, indent=2))
        return 1
    print(json.dumps(report, indent=2))
    return 0


if __name__ == "__main__":
    sys.exit(main())
