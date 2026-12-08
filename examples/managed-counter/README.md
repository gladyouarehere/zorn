# Managed counter: a two-principal live-edit demo and runbook

This example delegates **one** live cell to an agent that runs under a **different Unix UID**
from the operator, as specified by [DESIGN.md §8.5.1](../../DESIGN.md#851-managed-single-cell-updates-v02-release-contract).
The agent reads, verifies and live-migrates the counter using source text alone. The
operator reviews and decides capability requests, checkpoints, restarts and resumes. The
agent never receives the operator's socket, store, files or account.

```sh
make build-compiler                 # once, from the repository root
examples/managed-counter/run.sh     # about 10 s; exit 0 on success
```

`run.sh` prints a transcript tagged `[launcher]`, `[operator]` and `[agent]` and checks every
step (state, durable commit, grants and receipt, not only exit codes). Exit codes: `0`
demo completed, `1` a step did not behave as documented (the transcript says which), `2`
a prerequisite is missing (nothing was started), `130` interrupted. It removes everything
it created on every exit path.

The standalone [Quickstart](../../README.md#quickstart) and [counter example](../counter/)
are the **trusted** v0.1 interface for the operator's own tools. Never give an agent a
standalone socket or runtime directory instead of a managed stream: standalone clients
submit native code.

## What the launcher sets up

```
operator UID (your account)                              agent UID (first subordinate UID)
──────────────────────────────────────────               ──────────────────────────────────
launcher.py (trusted namespace setup)                    agent.sh — delegated fd + stdio only
  ├─ zornd --agent-fd FD ◄── socketpair ──────────► zorn managed --fd "$AGENT_FD" METHOD
  │    ├─ zorn-host --control-fd (private stream, no listener)
  │    └─ bwrap → zorn-build-job → worker (no network, no store, no descriptors)
  └─ operator.sh: zorn operator --socket $WORK/operator/run/operator.sock
```

| Path under `$WORK` (`/tmp/zorn-managed.XXXXXX`, `0711`) | Owner, mode | Contents |
|---|---|---|
| `operator/` | operator, `0700` | everything below; the agent cannot list or enter it |
| `operator/bin/` | operator, `0700`; binaries `0500` | copies of the production binaries `zornd`, `zorn-build-job`, `zorn-build-worker`, `zorn-host` (+ its stack profile), `zorn` |
| `operator/store/` | operator, `0700`, tmpfs `size=$MANAGED_COUNTER_QUOTA` | the managed store: `counter/control/` (proposal ledger) and `counter/cell/` (host journal, generations, checkpoints) |
| `operator/run/` | operator, `0700` | `operator.sock` (`0600`; the daemon also checks the peer UID) |
| `operator/log/` | operator, `0700` | `zornd-N.log`: daemon and host stderr, including the cell's `log` output |
| `kit/` | operator, `0755`, files read-only | the agent's release client `zorn`, `agent.sh` and the patch templates |
| `agent/` | agent, `0700` | the agent's `HOME`; its own scratch files |

The agent runs with `no_new_privs`, an explicit environment, no supplementary groups and no
capabilities. `AGENT_FD` identifies its only inherited descriptor besides stdio: the agent
end of the stream. `zornd` marks its own end close-on-exec, so neither the host nor a
build job inherits it. Before any proposal the demo has the agent try to
list the store and runtime directories, connect to `operator.sock`, read the daemon's
descriptors, signal it and discover standalone cells; each attempt must fail or the demo stops.

## Prerequisites

The managed release is qualified on **x86-64 Linux with glibc**. `run.sh` checks each item
and stops with a hint (exit 2) instead of running both roles under one UID.

| Requirement | Why | How to provide it |
|---|---|---|
| Unprivileged operator account, not root | the operator owns compiler, supervisor, host and store | run as yourself |
| A subordinate UID/GID range in `/etc/subuid` and `/etc/subgid` | the agent runs as the **first** subordinate ID: a real, distinct kernel UID that owns nothing of yours | an administrator, once: `usermod --add-subuids 100000-165535 --add-subgids 100000-165535 $USER` |
| `newuidmap`, `newgidmap` (setuid or file capabilities) | the launcher's normal unprivileged session must let the distro helpers acquire their mapping capabilities (`NoNewPrivs: 0`); the agent itself runs with `NoNewPrivs: 1` | Debian/Ubuntu `uidmap`; Arch `shadow`; Fedora `shadow-utils` |
| Unprivileged user namespaces | the operator maps exactly two identities: its own UID and the agent's subordinate UID | `sysctl kernel.unprivileged_userns_clone=1` where it exists; `user.max_user_namespaces > 0`; on Ubuntu 23.10+ check `kernel.apparmor_restrict_unprivileged_userns` |
| util-linux ≥ 2.39 (`unshare --map-users`, `setpriv`, `mount`) | colon-separated UID/GID maps and dropping to each principal | distribution package `util-linux` |
| bubblewrap at `/usr/bin/bwrap`, working inside a user namespace | every verification and build runs in a disposable sandbox; there is no unconfined fallback | package `bubblewrap`; the launcher probes it as the operator |
| `/usr/bin/cc` | the trusted system C compiler used by the build worker | gcc or clang |
| Python ≥ 3.9 at `/usr/bin/python3` | the launcher (socket pair, descriptor hand-off) and the JSON helpers | distribution package |
| Rust toolchain and `make` | to build the binaries | see the repository README |
| Your home directory closed to others (`chmod o-rwx ~`) | the agent's UID can read anything world-readable | `run.sh` refuses otherwise |

The namespace exists only for the run. Inside it only your UID and the agent's subordinate
UID are mapped; the launcher keeps namespace capabilities to mount the store and set ownership,
and starts every principal through `setpriv` without them. No network service is started and no
credential is created or stored.

## Build

`make build-compiler` builds the runtime and then the Cargo workspace:

- `runtime/build/zorn-host` with its `zorn-host.profile` stack qualification (the host
  refuses to run without it),
- `compiler/target/debug/zornd` (supervisor), `zorn-build-job` (in-sandbox runner),
  `zorn-build-worker` (frontend, verifier and code generator on untrusted input) and
  `zorn` (the release client both principals use).

These are the binaries the release gate runs. To use another build, point the launcher at it:
`ZORN_BIN_DIR=/path/with/the/four/binaries ZORN_HOST=/path/zorn-host run.sh`.
The launcher copies them into `operator/bin/` before starting, so rebuilding the checkout during
a run changes nothing, and nothing the agent can write is ever executed by the operator.

## What the demo does

1. **Provision.** Map the two identities, mount the quota-bounded store, copy the binaries,
   probe the sandbox.
2. **Bootstrap.** `zornd --cell counter --store … --runtime-dir … --agent-fd FD --initial counter.zorn`
   with no grants. The agent's isolation probes run.
3. **Read and migrate.** The agent runs `inspect`, `source`, `state`, then `verify` and `submit`
   [`patch_migrate.zorn`](patch_migrate.zorn), which adds `multiplier` with `..old`. Its
   `added_caps` is empty, so the supervisor dispatches it: receipt `committed` with `commit_id`
   and `generation`; `state` shows the new field.
4. **Deny.** The agent submits [`patch_clock.zorn`](patch_clock.zorn) (`clock`): receipt `pending`. It
   hands the `proposal_id` to the operator, who `review`s the exact source and capability delta and
   `deny`s. The agent's `proposal` query reports `denied` with `E_CAP_NOT_GRANTED`.
5. **Approve.** The agent submits [`patch_log.zorn`](patch_log.zorn) (`log`); the operator reviews and
   `approve`s that exact proposal: it commits with `granted: ["log"]`. Scope check: `verify` of
   the clock patch still reports `added_caps: ["clock"]`.
6. **Checkpoint and restart.** The operator checkpoints, the counter keeps ticking, the operator
   stops the daemon and starts a new one on the same store with a **fresh** socket pair. `inspect`
   reports `restored_tick`; the agent reads the current count rather than assuming every tick survived.
7. **Lost reply.** The agent submits [`patch_speed.zorn`](patch_speed.zorn); the launcher `SIGKILL`s the
   daemon while it builds. The client exits 3 with `E_TRANSPORT` and `error.details.proposal_id`.
   On a fresh channel the agent queries that ID, resends the **identical** params if the ID is
   unknown, and reads the durable outcome. A `not_committed` receipt is final; it is not permission to resend.
8. **Parked fault.** The agent deliberately parks the cell ([`patch_overflow.zorn`](patch_overflow.zorn)),
   reads `last_fault`, and commits a source repair ([`patch_repair.zorn`](patch_repair.zorn)). The repair
   passes probation and the cell runs again; the operator's invariant-checked `resume` then reports
   `E_NOT_PARKED` (nothing left to resume).
9. **Logs.** The daemon logs, readable only by the operator, contain the counter's `log` output.

## Agent runbook

The agent holds one connected stream. The examples below assume it is fd 3; in the launcher,
use `"$AGENT_FD"` instead. `zorn --json managed --fd FD METHOD` reads **one** params object from stdin and prints
one [§8.3 envelope](../../DESIGN.md). These are the commands [`agent.sh`](agent.sh) runs.

```sh
zorn=zorn                                     # the release client
field() { python3 -c 'import json,sys; print(json.load(sys.stdin)["result"][sys.argv[1]])' "$1"; }

printf '{}' | "$zorn" --json managed --fd 3 inspect > head.json   # status, commit_id, ir_hash, state_type_hash, granted
printf '{}' | "$zorn" --json managed --fd 3 source                # canonical text + ir_hash + commit_id of one generation
printf '{"path":"count"}' | "$zorn" --json managed --fd 3 state

# Fill the patch base from ONE reply: base #ir_hash, the old type hash for migrate, base_commit.
python3 - head.json patch_migrate.zorn > migrate.json <<'EOF'
import json, secrets, sys
h = json.load(open(sys.argv[1]))["result"]
text = open(sys.argv[2]).read().replace("{{ir_hash}}", h["ir_hash"]) \
    .replace("{{type_hash:CounterState}}", h["state_type_hash"])
print(json.dumps({"base_commit": h["commit_id"], "base_ir_hash": h["ir_hash"],
                  "source": text, "nonce": secrets.token_hex(16)}))
EOF
python3 -c 'import json,sys; p=json.load(open(sys.argv[1])); p.pop("nonce"); print(json.dumps(p))' migrate.json |
    "$zorn" --json managed --fd 3 verify                          # ir_hash + added_caps; no build, no mutation
"$zorn" --json managed --fd 3 submit < migrate.json > receipt.json # keep migrate.json until the receipt is terminal
printf '{"proposal_id":"%s"}' "$(field proposal_id < receipt.json)" | "$zorn" --json managed --fd 3 proposal
```

| Receipt `status` | Meaning | Next step |
|---|---|---|
| `committed` | durable at `commit_id`, `generation` | read `state`; build the next patch on the new head |
| `pending` | needs `added_caps`; **not installed** | give the operator the `proposal_id`, the capabilities and why; poll `proposal` |
| `dispatching` | approved or grant-free, outcome being settled | poll `proposal`; never resend |
| `denied` | operator refused (`E_CAP_NOT_GRANTED`) | do not resubmit the same request; change the approach |
| `failed`, `not_committed` | the host refused or rolled back; nothing committed | read the error, re-read the head, write a **new** proposal (new base, new nonce) |

| Client exit | Meaning |
|---|---|
| `0` | a valid result, including `pending`, `dispatching` and a known terminal receipt from `proposal` |
| `1` | compiler diagnostics (`diagnostics` holds them); this is not a transport failure |
| `2` | usage error, e.g. a missing `--fd` or malformed params |
| `3` | transport failure, untrustworthy reply or uncertain publication: **outcome unknown** (see below) |
| `4` | refused, denied, stale base, busy or rolled back; read `error.code` and `error.details` |

**Stale base** (`E_PATCH_STALE_BASE`): the head moved. Re-read `source`, reconcile your edit
with the new text and anchor it to the new `ir_hash` and `commit_id`; never just swap the hash.
Even a repair that keeps the same `ir_hash` has a new `commit_id`.
**Busy** (`E_CELL_BUSY`): this request did not dispatch. Wait and `inspect`.
**Unconfirmed dispatch or decision** (`E_TRANSPORT`): the proposal may already be durable.
Use `proposal` with the same ID; do not generate another nonce. A lost `checkpoint`/`resume`
reply has no proposal ID; inspect the host before taking further action.

### An uncertain result (exit 3)

`submit` obtains the cell name with `inspect` and computes the proposal ID before sending the patch. A lost patch reply still names it (if that preliminary `inspect` failed, the CLI did not send `submit`):

```json
{"command":"managed","ok":false,"error":{"code":"E_TRANSPORT","message":"EOF before reply",
 "details":{"proposal_id":"44aa…6ad2"}},"diagnostics":[]}
```

The ID is lowercase SHA-256 of the canonical JSON
`{"zorn":"proposal/v1","cell":NAME,"base_commit":N,"base_ir_hash":H,"source":TEXT,"nonce":NONCE}`
(§8.5.1); it depends only on your params and the cell name, so you can also recompute it. Then:

1. Do **not** submit again with a new nonce: that is a second, independent proposal.
2. Ask the operator for a fresh channel if the stream is closed. Query
   `printf '{"proposal_id":"%s"}' "$id" | zorn --json managed --fd "$AGENT_FD" proposal`.
3. `committed`, `denied`, `failed`, `not_committed`: that is the outcome. `pending`/`dispatching`:
   poll. `E_BAD_REQUEST` with `details.reason: "unknown_proposal"`: the supervisor never recorded
   it; resend the **identical** params file (same nonce, same base): the ID is the same, so a
   duplicate is impossible. `E_CELL_BUSY` while recovering: query again later.

### After a restart

A daemon restart (or crash recovery) resumes at the last durable commit from the newest
checkpoint on its chain. `inspect` reports `restored_tick` and `skipped_exec`. Uncheckpointed ticks need not survive; committed generations and grants do.

### A parked fault

A trap, deadline overrun or interrupt outside probation **parks** the cell with its state intact
(managed hosts run with a 200 ms step deadline and `--on-fault park`). `inspect` shows
`host_status: "parked"` and `last_fault` (`trap`, `function`, `line`, `column`, `expr`); `state`
still works. Recovery is a **source repair plus an invariant-checked operator resume**:

1. Read `last_fault` against `source`. Fix the code, and/or write a patch whose `migrate` rewrites
   the bad state (`return CounterState { count: 0, ..old };` in [`patch_repair.zorn`](patch_repair.zorn)).
2. `verify` and `submit` it like any patch. It runs one probation step; if that passes it commits
   and the cell continues, `host_status: "running"`. If the step faults, the patch rolls back
   (`failed`) and the cell keeps its previous code and state.
3. If the cell is still parked after a committed repair (or the fault needs no code change), ask
   the operator to `resume`. Resume re-checks the invariants first and answers `E_NOT_PARKED` if
   the cell is already running. The agent has no `resume`, `exec` or `tick`.

### Unavailable to the agent

Managed `eval`, `exec`, `call`, `apply`, `rollback`, `pause`, `tick`, `history`, raw RPC, bundles,
paths, raw IR, native units, `--grant`, toolchain options and snapshot overrides are not release
features: the client rejects them as usage errors (exit 2), and the agent endpoint answers
`E_UNKNOWN_METHOD` or `E_BAD_REQUEST` before any side effect. Standalone commands
(`zorn list/inspect/patch …`) find nothing to control. Do not look for the operator socket.

## Operator runbook

The operator uses `zorn --json operator --socket "$OPERATOR_SOCKET" METHOD`
(stdin: one params object), see [`operator.sh`](operator.sh):

| Method | Params | Use |
|---|---|---|
| `review` | `{"proposal_id": ID}` | exact submitted source, cell, base, `candidate_ir_hash`, `added_caps`, `decision` |
| `approve` | `{"proposal_id": ID}` | permits **one** dispatch of that exact pending proposal; rechecks base, candidate and delta; returns its receipt |
| `deny` | `{"proposal_id": ID}` | records the denial (renders as exit 4, `E_CAP_NOT_GRANTED`); terminal repeats report the recorded decision |
| `checkpoint` | `{}` | durable checkpoint of the live state now (`tick`) |
| `resume` | `{}` | invariant-checked resume of a parked cell |
| `restart` | `{}` | explicit host restart; also resets a latched `crash_loop` budget |

Approve only what you reviewed: the decision is bound to the proposal ID, which covers the cell,
base commit, base hash, exact source bytes and nonce. Approving one request grants nothing to
another; grants become durable only with the host's commit and stay unchanged on rollback.

**Start, stop, status.** Start `zornd --cell NAME --store DIR --runtime-dir DIR --agent-fd FD`
with `--initial FILE [--grant a,b]` only for an empty store; reopen without them (the store keeps
its seed identity and grants). The daemon prints one ready line
(`{"ready":true,"pid":…,"cell":…,"status":…,"operator_socket":…}`) or one error line on stderr.
`SIGTERM` stops it and its host. The agent's `inspect` and `proposal` are the status and receipt
lookups; `review` is the operator's.

**A fresh channel to the same store.** A daemon serves the stream it was started with; one store
has one daemon (it is locked). To give the agent a new channel, for example to look up a receipt
after a lost reply, stop the daemon (`SIGTERM`; after a crash wait for its host to exit), create a
new connected socket pair, start `zornd` on the **same** `--store` and `--runtime-dir`
without `--initial`, and hand the agent its end. `launcher.py` (`start_daemon`) does exactly this.
Proposal IDs, receipts and approvals live in the store's control ledger, so the lookup works on
the new channel; they are not credentials and mean nothing to another store.

**Cold reopen on a disk-backed store.** The tmpfs above ends with the run. To survive the loss
of the whole guest OS ([DESIGN.md §10.5](../../DESIGN.md#105-v06-disk-backed-cold-restart)),
keep the same store directory on ext4 with flushes enabled and follow the seed-once rule:

1. **Seed once.** With an empty store, start `zornd ... --initial FILE`. Submit patches and
   approve capabilities through the normal endpoints; take an explicit operator `checkpoint` and
   record its `path`, `bytes`, `tick` and each submit receipt outside the store.
2. **Stop and boot anew.** Stop the daemon (`SIGTERM`) and power off the guest. In the new OS
   instance mount the **same** ext4 filesystem (same UUID); never re-format or re-seed it.
3. **Reopen without `--initial`.** Start `zornd --cell NAME --store DIR --runtime-dir DIR
   --agent-fd FD` with a fresh socket pair. `--initial` is only for the first
   boot: on a store that already holds a managed identity a different seed is refused
   (`seed identity mismatch`), and the daemon never re-seeds or reformats an existing store. `inspect` reports the
   recovered `commit_id`, `ir_hash`, `granted` and `restored_tick`; read `state` and `source`.
4. **Look up, do not resend.** Query `managed proposal` with the recorded proposal IDs. A
   committed receipt names the same `commit_id`/`generation` as before the reboot; a pending
   receipt grants nothing until approved. A same-IR `migrate` appears once in the recovered
   journal; a lost reply is not evidence that its commit is absent, so look up the ID on the
   fresh channel before resubmitting the same nonce.

[`tests/reboot/README.md`](../../tests/reboot/README.md) provides the pinned QEMU ext4 guest
that exercises this with two distinct unprivileged UIDs, and
[`tests/reboot/clean.py`](../../tests/reboot/clean.py) runs this exact sequence.

**Limits.** All are service limits, not machine-wide guarantees:

| Limit | Value | When exceeded |
|---|---|---|
| store filesystem (ledger, journal, generations, checkpoints) | `MANAGED_COUNTER_QUOTA`, default `64m` tmpfs | a known publication failure is `E_STORE_WRITE`; an uncertain publication requires recovery. No approval or receipt is evicted. |
| request line / seed or merged canonical source | 1 MiB | `E_BAD_REQUEST`, `details.reason: "source_limit"` for programs |
| response frame | 16 MiB | `E_BAD_REQUEST`, `details.reason: "result_limit"` (page `state` with `path`, `offset`, `limit`, `depth`) |
| build job | 1 GiB address space per process, 64 MiB scratch, 8 MiB diagnostics, 10 s wall | `E_CC_FAILED`, `details.reason: "build_limit"`; sandbox failure: `"isolation_unavailable"` |
| cell | 200 ms per steady step, 64 MiB per allocation domain, park on fault | parked fault; repair as above |
| pending approvals | one per cell | another request needing approval: `E_CELL_BUSY` |
| operator connections | 8 concurrent | excess streams are refused before admission; the CLI may see `E_TRANSPORT` without a correlated reply |
| host crash recovery | retries after 100 ms, 1 s, 5 s | after the third failed restart, only operator `restart` clears the latch; 60 s continuously ready resets an unlatched budget |

The demo's tmpfs store lives as long as the run. A persistent deployment provides the same
shape on durable storage: an operator-owned `0700` store on a filesystem with a quota (for
example an XFS project quota or a dedicated loop-mounted filesystem), a `0700` runtime directory
with a short path (`operator.sock` must fit in 108 bytes), and an agent UID that cannot read either.

## Cleanup

`run.sh` owns the temporary workspace and prints its exact path before launch. Its exit trap removes **only that directory** after stopping the processes and unmounting the store. If the shell itself was killed, confirm that run is stopped before removing its directory from a namespace mapping the same subordinate UID **and GID**. Do not use a wildcard: another run may still own a live workspace.

## Files

| File | Role |
|---|---|
| [`run.sh`](run.sh) | preflight checks, then starts the launcher in a fresh user + mount namespace |
| [`launcher.py`](launcher.py) | trusted launcher: provisions directories, quota, binaries and the two identities; starts `zornd` with the socket pair; runs the steps |
| [`agent.sh`](agent.sh) | the agent's steps, using only the descriptor in `AGENT_FD` |
| [`operator.sh`](operator.sh) | the operator's decisions over `operator.sock` |
| [`counter.zorn`](counter.zorn) | the seed program (no capabilities) |
| `patch_*.zorn` | patch templates; `{{ir_hash}}` and `{{type_hash:CounterState}}` are filled from one `inspect` reply |
