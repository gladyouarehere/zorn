# Recover a failed job in a running processor

[`jobs.zorn`](jobs.zorn) is a capability-free cell that finishes one submitted job per tick. A job splits the cost of `qty` items at `unit_cents` each among `people`; the result is each person's share in cents. Two kinds of record break the feed's rules:

| Record | Domain error | Trap |
|---|---|---|
| `people: 0` | nothing to share among | `TRAP_DIV_ZERO` at `total / j.people` |
| `qty` below 0 | violates the feed's contract | `TRAP_ASSERT` at `assert j.qty >= 0` |

A trap in a step does not stop the process and does not restart the cell: the cell **parks** with its state intact (DESIGN.md §7.5). You inspect the fault and the pending record, then correct the record or skip it, and resume. Work already finished and jobs submitted while the cell was parked are kept.

## Why nothing is lost or done twice

A trapped step keeps the writes it made before the trap and does not advance the tick (DESIGN.md §7.5). `jobs.step` therefore computes the result first and records it afterwards:

```text
let share = share_cents(s.slots[s.next].job);   // may trap: nothing written yet
s.slots[s.next].outcome = Outcome::Done(share);
s.next = s.next + 1usize;
s.done = s.done + 1u32;
```

After a trap, `next` still points at the failing job and every earlier slot holds its result. `resume` runs the same step again on the same job: a corrected job is processed once, and a job that still fails parks the cell again. `skip` only acts when the job at `next` has the id you name, so a stale view cannot skip the wrong job.

| Entry | Effect |
|---|---|
| `submit <job>` | queues `{"id", "qty", "unit_cents", "people"}` behind every submitted job; `false` when all 16 slots are taken |
| `skip <id>` | marks the pending job `Skipped` and moves on, if it has this id; otherwise `false` and no change |

## Try it

From the repository root, after `make build-compiler`:

```sh
zorn=./compiler/target/debug/zorn
export ZORN_RUNTIME_DIR=$(mktemp -d /tmp/zorn-jobs.XXXXXX)
"$zorn" run examples/job-processor/jobs.zorn --detach
"$zorn" repl jobs
```

In the session (the prompt is `jobs> `):

```text
jobs> :call submit {"id": 1, "qty": 3, "unit_cents": 250, "people": 2}
true
jobs> :call submit {"id": 2, "qty": 3, "unit_cents": 100, "people": 0}
true
jobs> :inspect
cell_name: jobs
status: parked
…
last_fault: {"column":12,"expr":"total / j.people","function":"share_cents","kind":"trap","phase":"step","trap":"TRAP_DIV_ZERO",…}
jobs> state.slots[state.next].job
{
  "id": 2,
  "qty": 3,
  "unit_cents": 100,
  "people": 0
}
jobs> :call submit {"id": 3, "qty": 1, "unit_cents": 90, "people": 3}
true
jobs> :exec state.slots[state.next].job.people = 4;
applied
jobs> :resume
status: running
jobs> :state done
u32 #…
3
```

Job 2 is now `{"Done": 75}` and job 3, submitted while the cell was parked, `{"Done": 30}`. Skipping instead of correcting:

```text
jobs> :call submit {"id": 4, "qty": -2, "unit_cents": 100, "people": 1}
true
jobs> :call skip 4
true
jobs> :resume
status: running
```

`:quit` ends the session; the process keeps running. Stop it with `"$zorn" stop jobs`.

A state edit that breaks an invariant, such as `:exec state.next = 9usize;`, is refused with `E_INVARIANT_VIOLATION` and the state is restored; the cell stays parked. `:resume` on a running cell is `E_NOT_PARKED`. `:history` lists each accepted `submit`, `skip` and `exec` once, with its status; the refused edit is not recorded.

[`tests/e2e/linux-language/recover.sh`](../../tests/e2e/linux-language/recover.sh) runs this scenario and checks job ids, results, counters, history and the process id.
