#!/usr/bin/env python3
"""Independent managed wire 3 vectors. No CLI, host, worker or network required."""

import base64
import binascii
import codecs
import hashlib
import json
import re
import shutil
import tempfile
from dataclasses import dataclass
from pathlib import Path
from typing import BinaryIO

FRAME = 1 << 20
CHUNK = 1 << 16
U64 = (1 << 64) - 1
VECTORS = json.loads(Path(__file__).with_name("vectors.json").read_text(encoding="utf-8"))


class Refusal(Exception):
    def __init__(self, code, **details):
        super().__init__(code, details)
        self.code = code
        self.details = details


def refuses(code, call, *args, **details):
    try:
        call(*args)
    except Refusal as exc:
        assert exc.code == code, (exc.code, code)
        assert all(exc.details.get(key) == value for key, value in details.items()), exc.details
    else:
        raise AssertionError(f"expected {code}")


def sha(data):
    return hashlib.sha256(data).hexdigest()


def descriptor(data):
    return {"length": len(data), "sha256": sha(data)}


def chunk(data, offset):
    return {"offset": offset, **descriptor(data), "data": base64.b64encode(data).decode("ascii")}


def encode(value):
    return json.dumps(value, ensure_ascii=False, sort_keys=True, separators=(",", ":")).encode()


def unique(pairs):
    result = dict(pairs)
    if len(result) != len(pairs):
        raise Refusal("E_BAD_REQUEST")
    return result


def unsigned(value):
    if not re.fullmatch(r"0|[1-9][0-9]{0,19}", value) or int(value) > U64:
        raise Refusal("E_BAD_REQUEST")
    return int(value)


def invalid_number(_):
    raise Refusal("E_BAD_REQUEST")


def request(frame):
    if len(frame) - 1 > FRAME or not frame.endswith(b"\n") or b"\n" in frame[:-1]:
        raise Refusal("E_BAD_REQUEST")
    return json.loads(frame.decode("utf-8"), object_pairs_hook=unique, parse_int=unsigned,
                      parse_float=invalid_number, parse_constant=invalid_number)


def negotiate(offer, supported):
    if (not offer or any(type(v) is not int or not 1 <= v < 1 << 32 for v in offer)
            or len(set(offer)) != len(offer)):
        raise Refusal("E_BAD_REQUEST")
    common = next((v for v in offer if v in supported), None)
    if common is None:
        raise Refusal("E_PROTOCOL_VERSION", supported=supported)
    return common


def valid_range(offset, length, total):
    return (type(offset) is int and type(length) is int and 0 <= offset <= total
            and 1 <= length <= min(CHUNK, total - offset))


def validate(file, artifact, text):
    file.seek(0)
    digest = hashlib.sha256()
    remaining = artifact["length"]
    while data := file.read(CHUNK):
        if len(data) > remaining:
            raise Refusal("E_TRANSFER_INVALID", reason="length")
        remaining -= len(data)
        digest.update(data)
    if remaining:
        raise Refusal("E_TRANSFER_INVALID", reason="length")
    if digest.hexdigest() != artifact["sha256"]:
        raise Refusal("E_TRANSFER_INVALID", reason="digest")
    if text:
        file.seek(0)
        decoder = codecs.getincrementaldecoder("utf-8")()
        try:
            while data := file.read(CHUNK):
                decoder.decode(data)
            decoder.decode(b"", final=True)
        except UnicodeDecodeError as exc:
            raise Refusal("E_TRANSFER_INVALID", reason="utf8") from exc
    file.seek(0)


@dataclass
class Transfer:
    role: str
    artifact: dict
    file: BinaryIO
    upload: bool
    text: bool
    anchor: tuple | None = None
    size: int = 0
    sealed: bool = False


class Transfers:
    """A model with exact reservation accounting and temporary files for transfer bytes."""

    def __init__(self, root, storage, slots):
        self.root = root
        self.storage = storage
        self.slots = slots
        self.reserved = 0
        self.serial = 0
        self.live = {}

    def open(self, role, artifact, *, read=None, text=True, anchor=None):
        if len(self.live) == self.slots:
            raise Refusal("E_TRANSFER_LIMIT", resource="in_flight", limit=self.slots)
        length = artifact["length"]
        if length > self.storage - self.reserved:
            raise Refusal("E_TRANSFER_LIMIT", resource="storage", limit=self.storage)
        file = tempfile.TemporaryFile(dir=self.root) if read is None else read.open("rb")
        self.serial += 1
        token = f"{self.serial:032x}"  # Deterministic labels for the oracle only.
        self.live[token] = Transfer(role, artifact, file, read is None, text, anchor)
        self.reserved += length
        return token

    def close(self, role, token):
        transfer = self.live.get(token)
        if transfer and transfer.role == role:
            transfer.file.close()
            self.reserved -= transfer.artifact["length"]
            del self.live[token]

    def expire_all(self):
        for token, transfer in list(self.live.items()):
            self.close(transfer.role, token)

    def scoped(self, role, token, *, upload):
        transfer = self.live.get(token)
        if transfer is None or transfer.role != role:
            raise Refusal("E_TRANSFER_STATE", reason="unknown_transfer")
        if transfer.upload != upload:
            raise Refusal("E_TRANSFER_STATE", reason="wrong_direction")
        return transfer

    def get(self, role, token, offset, length):
        transfer = self.scoped(role, token, upload=False)
        if not valid_range(offset, length, transfer.artifact["length"]):
            raise Refusal("E_TRANSFER_STATE", reason="range")
        transfer.file.seek(offset)
        return chunk(transfer.file.read(length), offset)

    def put(self, role, token, payload):
        transfer = self.scoped(role, token, upload=True)
        if transfer.sealed:
            raise Refusal("E_TRANSFER_STATE", reason="sealed")
        offset, length = payload["offset"], payload["length"]
        if (not valid_range(offset, length, transfer.artifact["length"])
                or offset > transfer.size
                or offset < transfer.size < offset + length):
            raise Refusal("E_TRANSFER_STATE", reason="range", next_offset=transfer.size)
        try:
            data = base64.b64decode(payload["data"], validate=True)
        except (binascii.Error, ValueError) as exc:
            raise Refusal("E_TRANSFER_INVALID", reason="encoding") from exc
        if base64.b64encode(data).decode("ascii") != payload["data"]:
            raise Refusal("E_TRANSFER_INVALID", reason="encoding")
        if len(data) != length:
            raise Refusal("E_TRANSFER_INVALID", reason="length")
        if sha(data) != payload["sha256"]:
            raise Refusal("E_TRANSFER_INVALID", reason="digest")
        transfer.file.seek(offset)
        if offset < transfer.size:
            if transfer.file.read(length) != data:
                raise Refusal("E_TRANSFER_STATE", reason="conflict", next_offset=transfer.size)
        else:
            transfer.file.write(data)
            transfer.size += length
        return self.status(role, token)["next_offset"]

    def status(self, role, token):
        transfer = self.scoped(role, token, upload=True)
        return {"next_offset": transfer.size, "sealed": transfer.sealed}

    def seal(self, role, token):
        transfer = self.scoped(role, token, upload=True)
        if transfer.size != transfer.artifact["length"]:
            raise Refusal("E_TRANSFER_STATE", reason="incomplete", next_offset=transfer.size)
        try:
            validate(transfer.file, transfer.artifact, transfer.text)
        except Refusal:
            self.close(role, token)
            raise
        transfer.sealed = True
        return transfer.artifact

    def upload(self, role, data, *, text=True, anchor=None):
        token = self.open(role, descriptor(data), text=text, anchor=anchor)
        for offset in range(0, len(data), CHUNK):
            self.put(role, token, chunk(data[offset:offset + CHUNK], offset))
        self.seal(role, token)
        return token


def proposal_id(file, *, cell, base, nonce):
    """Stream the frozen canonical JSON preimage, with no source-sized string."""
    commit, ir_hash = base
    header = encode({"agentlang": "proposal/v1", "base_commit": commit,
                     "base_ir_hash": ir_hash, "cell": cell, "nonce": nonce})
    digest = hashlib.sha256(header[:-1] + b',"source":"')
    decoder = codecs.getincrementaldecoder("utf-8")()
    file.seek(0)
    while data := file.read(CHUNK):
        digest.update(encode(decoder.decode(data))[1:-1])
    decoder.decode(b"", final=True)
    digest.update(b'"}')
    return digest.hexdigest()


class Managed:
    """Durable transitions are abstract commit facts, independent of production journals."""

    def __init__(self, root, base):
        self.root = root
        self.head = base
        self.transfers = Transfers(root, 4 * FRAME, 8)
        self.receipts = {}
        self.durable_limit = FRAME
        self.durable_bytes = 0
        self.grants = set()
        self.repairs = 0
        self.host_commits = {}

    def recheck(self, base):
        if base != self.head:
            raise Refusal("E_PATCH_STALE_BASE", base_commit=base[0], base_ir_hash=base[1],
                          commit_id=self.head[0], ir_hash=self.head[1])

    def submit(self, token, nonce, added_caps=(), loss=None):
        transfer = self.transfers.scoped("agent", token, upload=True)
        if not transfer.sealed:
            raise Refusal("E_TRANSFER_STATE", reason="incomplete", next_offset=transfer.size)
        base = transfer.anchor
        pid = proposal_id(transfer.file, cell="counter", base=base, nonce=nonce)
        if pid in self.receipts:
            return pid, self.receipts[pid]["status"]
        self.recheck(base)

        artifact = transfer.artifact
        source = self.root / artifact["sha256"]
        if not source.exists():
            if artifact["length"] > self.durable_limit - self.durable_bytes:
                raise Refusal("E_TRANSFER_LIMIT", resource="storage", limit=self.durable_limit)
            transfer.file.seek(0)
            with source.open("xb") as out:
                shutil.copyfileobj(transfer.file, out, CHUNK)
            self.durable_bytes += artifact["length"]
        with source.open("rb") as file:
            validate(file, artifact, text=True)
            transfer.file.seek(0)
            while data := file.read(CHUNK):
                if transfer.file.read(len(data)) != data:
                    raise Refusal("E_STORE_CORRUPT")

        self.receipts[pid] = {"proposal_id": pid, "base_commit": base[0], "base_ir_hash": base[1],
                              "patch": artifact, "candidate_ir_hash": base[1],
                              "added_caps": added_caps, "status": "pending" if added_caps else "dispatching"}
        if not added_caps:
            self.dispatch(pid, loss)
        return pid, self.receipts[pid]["status"]

    def proposal(self, pid):
        if pid not in self.receipts:
            raise Refusal("E_BAD_REQUEST", reason="unknown_proposal")
        return self.receipts[pid].copy()

    def review(self, pid):
        entry = self.proposal(pid)
        source = self.root / entry["patch"]["sha256"]
        token = self.transfers.open("operator", entry["patch"], read=source)
        return token, {k: v for k, v in entry.items() if k != "status"}

    def approve(self, approval, loss=None):
        pid = approval["proposal_id"]
        entry = self.receipts[pid]
        if approval != {k: v for k, v in entry.items() if k != "status"}:
            raise Refusal("E_BAD_REQUEST", reason="approval_mismatch")
        if entry["status"] != "pending":
            return entry["status"]
        try:
            self.recheck((entry["base_commit"], entry["base_ir_hash"]))
        except Refusal:
            entry["status"] = "failed"
            raise
        entry["status"] = "dispatching"
        self.dispatch(pid, loss)
        return entry["status"]

    def dispatch(self, pid, loss):
        entry = self.receipts[pid]
        self.recheck((entry["base_commit"], entry["base_ir_hash"]))
        if loss == "before_host_commit":
            raise Refusal("E_TRANSPORT", proposal_id=pid)
        self.head = (self.head[0] + 1, entry["candidate_ir_hash"])
        self.repairs += 1
        self.grants.update(entry["added_caps"])
        self.host_commits[pid] = ((entry["base_commit"], entry["base_ir_hash"]),
                                  self.head, entry["added_caps"])
        if loss == "after_host_commit":
            raise Refusal("E_TRANSPORT", proposal_id=pid)
        entry["status"] = "committed"

    def recover(self):
        self.transfers.expire_all()
        for pid, entry in self.receipts.items():
            source = self.root / entry["patch"]["sha256"]
            try:
                with source.open("rb") as file:
                    validate(file, entry["patch"], text=True)
            except (OSError, Refusal) as exc:
                raise Refusal("E_STORE_CORRUPT") from exc
            fact = self.host_commits.get(pid)
            if fact:
                parent, head, delta = fact
                if (parent != (entry["base_commit"], entry["base_ir_hash"])
                        or head[1] != entry["candidate_ir_hash"]
                        or delta != entry["added_caps"]):
                    raise Refusal("E_STORE_CORRUPT")
            if entry["status"] == "dispatching":
                entry["status"] = "committed" if fact else "not_committed"


def framing_vectors():
    for case in VECTORS["negotiation"]:
        args = case["offer"], case["supported"]
        if "error" in case:
            refuses(case["error"], negotiate, *args, supported=case["supported"])
        else:
            assert negotiate(*args) == case["selected"]
    refuses("E_BAD_REQUEST", negotiate, [3, 3], [3, 2])

    body = b'{"v":3,"id":"1","method":"source_open","params":{}}'
    at_limit = body.ljust(FRAME, b" ")
    assert request(at_limit + b"\n")["method"] == "source_open"
    refuses("E_BAD_REQUEST", request, at_limit + b" \n")
    for bad in (b'{"v":3,"\\u0076":2}', b'{"offset":-0}', b'{"offset":1e0}',
                b'{"offset":18446744073709551616}'):
        refuses("E_BAD_REQUEST", request, bad + b"\n")
    assert request(b'{"commit_id":18446744073709551615}\n')["commit_id"] == U64


def chunk_vectors(root):
    vector = VECTORS["utf8"]
    artifact, chunks = vector["artifact"], vector["chunks"]
    transfers = Transfers(root, artifact["length"], 2)
    token = transfers.open("agent", artifact)
    refuses("E_TRANSFER_LIMIT", transfers.open, "agent", artifact, resource="storage")
    refuses("E_TRANSFER_STATE", transfers.put, "agent", token, chunks[1], reason="range", next_offset=0)
    refuses("E_TRANSFER_STATE", transfers.get, "agent", token, 0, 1, reason="wrong_direction")
    refuses("E_TRANSFER_STATE", transfers.seal, "operator", token, reason="unknown_transfer")
    refuses("E_TRANSFER_INVALID", transfers.put, "agent", token, {**chunks[0], "data": "QcN="},
            reason="encoding")  # Same decoded bytes with nonzero base64 pad bits.
    refuses("E_TRANSFER_INVALID", transfers.put, "agent", token, {**chunks[0], "length": 1},
            reason="length")
    refuses("E_TRANSFER_INVALID", transfers.put, "agent", token, {**chunks[0], "sha256": "0" * 64},
            reason="digest")
    assert transfers.put("agent", token, chunks[0]) == 2
    assert transfers.status("agent", token) == {"next_offset": 2, "sealed": False}
    assert transfers.put("agent", token, chunks[0]) == 2  # Reconnect after losing the ack.
    assert transfers.reserved == artifact["length"]
    refuses("E_TRANSFER_STATE", transfers.put, "agent", token, chunk(b"AB", 0), reason="conflict")
    refuses("E_TRANSFER_STATE", transfers.put, "agent", token, chunk(b"AB", 1), reason="range")
    refuses("E_TRANSFER_STATE", transfers.seal, "agent", token, reason="incomplete", next_offset=2)
    for payload in chunks[1:]:
        transfers.put("agent", token, payload)
    assert transfers.seal("agent", token) == artifact
    assert transfers.seal("agent", token) == artifact
    assert transfers.live[token].file.read() == vector["text"].encode()
    refuses("E_TRANSFER_STATE", transfers.put, "agent", token, chunks[0], reason="sealed")
    transfers.close("operator", token)
    assert transfers.reserved == artifact["length"]
    transfers.close("agent", token)
    transfers.close("agent", token)
    assert transfers.reserved == 0

    for raw, expected, reason in ((b"a", descriptor(b"b"), "digest"),
                                  (b"\xe2\x82", descriptor(b"\xe2\x82"), "utf8")):
        token = transfers.open("agent", expected)
        transfers.put("agent", token, chunk(raw, 0))
        refuses("E_TRANSFER_INVALID", transfers.seal, "agent", token, reason=reason)
        refuses("E_TRANSFER_STATE", transfers.status, "agent", token, reason="unknown_transfer")
        assert transfers.reserved == 0
    transfers.upload("agent", b"")
    transfers.upload("agent", b"")
    refuses("E_TRANSFER_LIMIT", transfers.open, "agent", descriptor(b""), resource="in_flight")
    transfers.expire_all()


def large_vectors(root):
    vector = VECTORS["large_source"]
    source = (vector["prefix"] * vector["repeat"] + vector["suffix"]).encode()
    artifact = vector["artifact"]
    assert descriptor(source) == artifact and artifact["length"] > FRAME
    path = root / "canonical"
    path.write_bytes(source)
    proposal = VECTORS["proposal"]
    base = proposal["base_commit"], proposal["base_ir_hash"]
    transfers = Transfers(root, 6 * FRAME, 6)
    read = transfers.open("agent", artifact, read=path, anchor=base)
    worker_seed = transfers.open("worker", artifact)
    newer = root / "canonical-next"
    newer.write_bytes(source)
    next_read = transfers.open("agent", artifact, read=newer, anchor=(base[0] + 1, base[1]))
    assert transfers.live[read].anchor != transfers.live[next_read].anchor
    transfers.close("agent", next_read)
    # A later different-IR publication points at distinct bytes. The old open file is pinned.
    newer.write_bytes(b"new canonical source\n")
    newer.replace(path)
    refuses("E_TRANSFER_STATE", transfers.get, "operator", read, 0, 1, reason="unknown_transfer")
    refuses("E_TRANSFER_STATE", transfers.get, "agent", read, U64, 2, reason="range")
    # Same immutable bytes across an advance of head. Text scalars may cross full-size chunks.
    for offset in range(0, artifact["length"], CHUNK):
        payload = transfers.get("agent", read, offset, min(CHUNK, artifact["length"] - offset))
        frame = {"v": 3, "id": "copy", "method": "put_chunk",
                 "params": {"transfer_id": worker_seed, "chunk": payload}}
        assert request(encode(frame) + b"\n") == frame
        transfers.put("worker", worker_seed, payload)
    assert transfers.seal("worker", worker_seed) == artifact

    patch = proposal["source"].encode().replace(b" {\n", b" {\n" + source.split(b"cell counter")[0], 1)
    assert len(patch) > FRAME
    worker_base = transfers.upload("worker", source, anchor=base)
    worker_patch = transfers.upload("worker", patch, anchor=base)
    assert transfers.live[worker_base].artifact == artifact
    assert transfers.live[worker_patch].artifact != artifact
    native = transfers.upload("host", b"\x7fELF\xff\0", text=False)
    assert transfers.status("host", native)["sealed"]
    transfers.expire_all()

    service = Managed(root, base)
    service.durable_limit = 2 * FRAME
    upload = service.transfers.upload("agent", patch, anchor=base)
    pid, status = service.submit(upload, proposal["nonce"], ("log",))
    assert status == "pending" and service.head == base and not service.grants
    review, approval = service.review(pid)
    reviewed = service.transfers.live[review]
    validate(reviewed.file, approval["patch"], text=True)
    assert reviewed.artifact == descriptor(patch)
    assert service.transfers.get("operator", review, len(patch) - 2, 2) == chunk(b"}\n", len(patch) - 2)
    assert service.approve(approval) == "committed"
    service.recover()
    assert service.head == (base[0] + 1, base[1]) and service.repairs == 1 and service.grants == {"log"}


def mutation_vectors(root):
    vector = VECTORS["proposal"]
    base = vector["base_commit"], vector["base_ir_hash"]
    nonce, pid = vector["nonce"], vector["proposal_id"]
    patch = vector["source"].encode()
    assert descriptor(patch) == vector["patch"]
    service = Managed(root, base)
    transfers = service.transfers
    partial = transfers.open("agent", vector["patch"], anchor=base)
    refuses("E_TRANSFER_STATE", service.submit, partial, nonce, reason="incomplete")
    token = transfers.upload("agent", patch, anchor=base)
    assert proposal_id(transfers.live[token].file, cell="counter", base=base, nonce=nonce) == pid

    service.durable_limit = len(patch) - 1
    refuses("E_TRANSFER_LIMIT", service.submit, token, nonce, resource="storage")
    assert not service.receipts and service.head == base and service.repairs == 0 and not service.grants
    assert service.durable_bytes == 0
    refuses("E_BAD_REQUEST", service.proposal, pid, reason="unknown_proposal")
    assert service.repairs == 0
    service.durable_limit = len(patch)

    pending_nonce = "1" * 32
    pending, status = service.submit(token, pending_nonce, ("log",))
    assert status == "pending" and not service.grants
    read, approval = service.review(pending)
    assert transfers.get("operator", read, 0, len(patch)) == chunk(patch, 0)
    refuses("E_BAD_REQUEST", service.approve, {**approval, "added_caps": ("clock",)}, reason="approval_mismatch")
    assert service.head == base and service.receipts[pending]["status"] == "pending"
    assert service.durable_bytes == len(patch)

    # A grant-free, same-IR repair makes the still-pending approval stale.
    refuses("E_TRANSPORT", service.submit, token, nonce, (), "after_host_commit", proposal_id=pid)
    assert service.receipts[pid]["status"] == "dispatching"
    service.recover()
    assert service.receipts[pid]["status"] == "committed"
    refuses("E_TRANSFER_STATE", transfers.get, "operator", read, 0, 1, reason="unknown_transfer")
    refuses("E_TRANSFER_STATE", transfers.status, "agent", partial, reason="unknown_transfer")
    retry = transfers.upload("agent", patch, anchor=base)
    assert service.submit(retry, nonce) == (pid, "committed")  # Lookup before the stale check.
    refuses("E_PATCH_STALE_BASE", service.submit, retry, "2" * 32, base_commit=base[0],
            commit_id=base[0] + 1, base_ir_hash=base[1], ir_hash=base[1])
    refuses("E_PATCH_STALE_BASE", service.approve, approval, commit_id=base[0] + 1)
    assert service.repairs == 1 and not service.grants and service.receipts[pending]["status"] == "failed"

    current = transfers.upload("agent", patch, anchor=service.head)
    other = proposal_id(transfers.live[current].file, cell="counter", base=service.head, nonce=nonce)
    assert other != pid
    refuses("E_TRANSPORT", service.submit, current, nonce, (), "before_host_commit", proposal_id=other)
    service.recover()
    again = transfers.upload("agent", patch, anchor=service.head)
    assert service.submit(again, nonce) == (other, "not_committed")
    assert service.repairs == 1 and service.head == (base[0] + 1, base[1])
    transfers.expire_all()
    (root / vector["patch"]["sha256"]).write_bytes(patch + b"!")
    refuses("E_STORE_CORRUPT", service.recover)
    assert service.repairs == 1


def offline_vectors(root):
    vector = VECTORS["large_source"]
    raw = (vector["prefix"] * vector["repeat"] + vector["suffix"]).encode()
    patch = VECTORS["proposal"]
    base = patch["base_commit"], patch["base_ir_hash"]
    result = {"format": "agentlang.managed-source/v3", "commit_id": base[0], "ir_hash": base[1],
              "artifact": vector["artifact"]}
    saved = encode({"ok": True, "command": "managed", "result": result, "diagnostics": []})

    def prepare(envelope, companion, pristine, read_edit):
        snapshot = request(envelope + b"\n")["result"]
        with companion.open("rb") as file:
            validate(file, snapshot["artifact"], text=True)
        if pristine != snapshot["ir_hash"]:
            raise Refusal("E_PATCH_STALE_BASE", expected=snapshot["ir_hash"], actual=pristine)
        # In this protocol fixture the compiler supplies the already-checked patch bytes.
        return {"format": "agentlang.managed-patch/v3", "base_commit": snapshot["commit_id"],
                "base_ir_hash": snapshot["ir_hash"], "patch": descriptor(read_edit())}

    def unavailable_edit():
        raise AssertionError("prepare read the edit before validating the base")

    companion = root / "saved.al"
    companion.write_bytes(raw[:-1])
    refuses("E_TRANSFER_INVALID", prepare, saved, companion, base[1], unavailable_edit,
            reason="length")
    companion.write_bytes(raw[:-1] + b"!")
    refuses("E_TRANSFER_INVALID", prepare, saved, companion, base[1], unavailable_edit,
            reason="digest")
    companion.write_bytes(raw)
    refuses("E_PATCH_STALE_BASE", prepare, saved, companion, "b" * 64, unavailable_edit,
            expected=base[1], actual="b" * 64)
    assert prepare(saved, companion, base[1], lambda: patch["source"].encode()) == {
        "format": "agentlang.managed-patch/v3",
        "base_commit": 9007199254740993,
        "base_ir_hash": base[1],
        "patch": patch["patch"],
    }


def main():
    framing_vectors()
    for test in (chunk_vectors, large_vectors, mutation_vectors, offline_vectors):
        with tempfile.TemporaryDirectory(prefix="managed-large-contract-") as root:
            test(Path(root))
    print("managed wire 3 oracle passed (framing, transfers, approval, recovery and offline handoff)")


if __name__ == "__main__":
    main()
