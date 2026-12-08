# Managed control model

Run `python3 tests/model/managed_control.py` (standard library only, about 10 s). It checks DESIGN.md §8.5.1 and amendments A45–A47 against a bounded model of one managed cell: the agent, the operator, the supervisor (`zornd`) with its control ledger, and the host with its §7.8 journal. It does not test the Rust supervisor, the C host or the sockets.

Exit 0 prints state and edge counts per configuration, the number of explored edges per branch kind, the injected protocol bugs that were caught, and the replay result for `traces.json`. Exit 1 prints the first violated property with a shortest step trace from the initial state (breadth-first search). A branch kind that no configuration reaches is also a failure.

## What is modelled

The store starts at commit 1, program `P`, no grants, visible counter `count = 41`. Every proposal names base commit 1 and base IR `P`:

| ID | Candidate | Added caps | Effect when committed |
|---|---|---|---|
| `R` | `P` (same-IR repair) | none | `count + 1` |
| `S` | `P`, same source as `R` with a fresh nonce: a distinct ID the agent may send by hand after losing `R`'s reply | none | `count + 1` |
| `G` | `Q` | `log` | `count + 10`, grants `{log}` |

The state keeps three layers apart:

- **Durable:** the synced host journal (commit id, parent, IR, grants, `managed:` note, count) and the synced control ledger (`pending`, `dispatching`, then one of `committed`, `denied`, `failed`, `not_committed`).
- **In flight:** an unsynced tail record of each journal, the supervisor's running job and mode (`ready`, `recovering`, `down`), the host's job, and the messages on the private host stream. A dispatch that was already written can still reach the old host after the link breaks.
- **Observed:** the replies the agent and operator received, including `lost` (`E_TRANSPORT`, outcome unknown).

Faults are a supervisor crash, a host crash, loss of the private stream and loss of one client reply. A crash or a reap with a written but unsynced tail record branches into both surviving prefixes: the record survived, or it did not. An uncertain sync result is modelled as that crash because the writer stops either way. A probation trap is a normal outcome, not a fault. On loss of its supervisor the host finishes its current job, drops the reply and exits; recovery either waits for that or kills the host, restarts it and only then reads the journal.

The search is exhaustive within three bounds and claims nothing beyond them:

| Config | Agent proposals | Faults per path | Operator requests |
|---|---|---|---|
| `all` | `R`, `G`, `S` | 1 | 2 |
| `repair` | `R`, `S` | 2 | 0 |
| `grant` | `G` | 2 | 2 |

## Checked properties

In every reachable state: at most one commit per proposal ID; every managed commit has the proposal's base commit as parent and its exact candidate (so two proposals on one base never both commit, and `S` never repeats `R`'s repair); a commit reaches the host only after a durable `dispatching` record and never after `denied`; grants only come from committed proposals; no ledger failure or agent-visible failure (`E_PATCH_STALE_BASE`, `denied`, `failed:*`, `not_committed`) for a proposal that has a commit in the journal or its unsynced tail; a `committed` ledger record names a durable host commit; every observed receipt is a durable ledger record; a stale answer requires a changed base; at most one dispatch message per ID. On every verify reply: no durable or in-flight change. In every quiescent state: no unreconciled `dispatching` record and the counter equals 41 plus the effects of the committed chain. A non-quiescent state without a successor is a deadlock.

The run also injects each of these supervisor bugs in turn and fails if the checker does not catch it: an IR-only base check, a stale check before the ID lookup, replying before a ledger sync, dispatching before the `dispatching` sync, queries that read the unsynced tail, approval after a denial, classifying absence while the old host may still commit, re-dispatching an interrupted intent, and treating a lost host reply as a failure.

## Replay traces (`traces.json`)

Each trace names its configuration, the exact step labels from the initial state, and the expected replies, final journal, final ledger and dispatch counts. The script replays every trace, requires each step to be uniquely enabled and every property to hold, and compares the result. `--refresh-traces` rewrites the expectations from the replay; review that diff by hand.

| Trace | Acceptance item |
|---|---|
| `verify-approve-commit` | verify-only read, pending grant, exact approval |
| `deny-then-approve` | a denied proposal grants nothing; a repeat reports the recorded decision |
| `pending-to-stale` | pending → stale after a grant-free repair advanced the base |
| `committed-reply-lost` | synced commit → lost reply; fresh nonce is stale, same ID returns `committed`; counter moves once |
| `probation-trap` | terminal failure without commit or grant |
| `host-commit-tail-dropped` / `host-commit-tail-kept` | both surviving prefixes of an uncertain host append; the first is the no-surviving-commit witness |
| `approval-tail-dropped` / `approval-tail-kept` | both surviving prefixes of the approve+dispatching ledger record; a surviving intent is reconciled, never re-sent |
| `old-host-commits-after-daemon-crash` | a lost acknowledgement is not a failure: the old host commits after the supervisor died |
| `crash-during-reconcile` | second fault before the reconciled receipt syncs |

Step labels: `agent:METHOD:ID` and `operator:METHOD:G` send a request; `daemon:submit|approve|approve-stale|deny:ID` start a job and write its ledger record; `daemon:ledger-sync` syncs the ledger tail; `daemon:dispatch:ID` sends to the host; `host:recv|tick|trap|write|sync:ID` are the host gate, probation outcome, journal write and journal sync; `daemon:host-reply:ID` writes the terminal record; `daemon:reply:WHO:METHOD:ID` delivers a reply; `daemon:host-lost`, `daemon:reopen`, `daemon:reap`, `host:exit`, `daemon:host-start`, `daemon:reconcile-committed|absent:ID` and `daemon:ready` are recovery; `fault:*` labels are faults, with `[tail-kept]` or `[tail-dropped]` when an unsynced record exists.

Implementation proofs map these steps to deterministic failure hooks (no sleeps). Generation numbers, reservations, checkpoints, the crash-loop budget, bootstrap and build isolation are outside this model.
