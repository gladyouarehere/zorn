# A work queue split across files

One capability-free cell, `work_queue`, keeps a bounded FIFO of job ids. Its source is split across three members of [`queue.zornproj`](queue.zornproj). The manifest lists them in declaration order:

| Member | Contents | Uses |
|---|---|---|
| [`types.zorn`](types.zorn) | `QueueState`, the ring buffer. A comment at the end of the file carries over to the first operation. | — |
| [`queue/operations.zorn`](queue/operations.zorn) | `queue_capacity`, `queue_push`, `queue_pop`, `queue_front` | `QueueState` |
| [`cell.zorn`](cell.zorn) | the cell, its invariants, `init`/`step` and the entries | `QueueState`, the operations |

The program has one namespace, without imports. Moving complete declarations between members does not change the program as long as their order and comments stay the same.

The same queue with its capacity stated only once is in [`with-extents/`](#one-capacity-literal-with-extents). It uses the v0.4 fixed-array forms `.len` and `[e; _]` (DESIGN.md §10.3).

## Behavior

The queue has a **capacity of 4 jobs**, fixed by `items: [i64; 4]`. `step` does nothing: only the entries change the queue.

| Entry | Result | Empty queue | Full queue |
|---|---|---|---|
| `enqueue <job>` | `true` if `job` was queued behind all queued jobs | queues it | `false`. The queued jobs are unchanged and `rejected` is incremented. |
| `dequeue` | `{"some": job}` for the oldest job, which is removed | `null`, no change | returns the oldest job |
| `peek` | the job `dequeue` would return, which stays queued | `null` | the oldest job |
| `size` | number of queued jobs, `0`–`4` | `0` | `4` |

In the state, `head` is the slot of the oldest job and `len` is the number of queued jobs. Slots outside the occupied window hold `0`. The invariants `head < 4` and `len <= 4` hold after every entry.

## Run it now

From the repository root, run `make build-compiler` once (the walkthrough also needs `jq`). This uses the v0.3 `.zornproj` directly, from a private copy you can edit.

```sh
(
set -eu
umask 077
zorn=./compiler/target/debug/zorn
export ZORN_HOST="$PWD/runtime/build/zorn-host"
tmp=$(mktemp -d /tmp/zorn-work-queue.XXXXXX)
export ZORN_RUNTIME_DIR="$tmp/rt"
id=work_queue
cleanup() {
    if "$zorn" stop "$id" --json > "$tmp/stopped.json" &&
        jq -e '.result.stopped == true' "$tmp/stopped.json" >/dev/null; then
        rm -rf -- "$tmp"
    else
        printf 'Kept %s; remove it only once no cell is running there.\n' "$tmp" >&2
        return 1
    fi
}
trap cleanup EXIT
trap 'exit 130' INT TERM
install -d -m 700 "$ZORN_RUNTIME_DIR" "$tmp/project" "$tmp/project/queue"
install -m 600 examples/work-queue/queue.zornproj examples/work-queue/types.zorn examples/work-queue/cell.zorn "$tmp/project/"
install -m 600 examples/work-queue/queue/operations.zorn "$tmp/project/queue/"
project="$tmp/project/queue.zornproj"
"$zorn" run "$project" --paused --detach --json > "$tmp/started.json"
id=$(jq -er '.result.id' "$tmp/started.json")

"$zorn" call "$id" enqueue 101 --json | jq -e '.result.value == true'
"$zorn" call "$id" enqueue 202 --json | jq -e '.result.value == true'
"$zorn" call "$id" dequeue --json | jq -e '.result.value == {"some":101}'
"$zorn" state "$id" --json | jq -e '.result.value == {"items":[0,202,0,0],"head":1,"len":1,"rejected":0}'
# Optional: insert the reference edit commands below here, before this subshell exits.
)
```

`check`, `ir`, `build` and `run` accept `queue.zornproj` directly. `pack` prints canonical `.zorn` without building it. `build` writes `queue.zornbundle` next to the manifest by default; use `-o` to build into a temporary directory instead. Do not commit generated bundles or live stores.

## The reference edit: positive job ids

The seed accepts any `i64`, including `0`, the value of a free slot. The reference edit refuses job ids of `0` or less. It changes only `queue_push` in `queue/operations.zorn`:

```diff
 /// Appends `job` at the tail. Returns false and leaves every queued job in place when the
-/// queue is full; the refusal is counted in `rejected`.
+/// queue is full; the refusal is counted in `rejected`. Job ids are positive: 0 marks a free
+/// slot, so a job id of 0 or below is refused without being counted.
 fn queue_push(inout q: QueueState, job: i64) -> bool {
+    if job <= 0 {
+        return false;
+    }
     if q.len == queue_capacity() {
```

The edit changes code, not the state layout. To try it on the still-running cell, insert these commands before the end of the subshell above. Make the edit shown in the diff when the editor opens.

```sh
"$zorn" call "$id" enqueue -5 --json | jq -e '.result.value == true'
"$zorn" source "$id" --json > "$tmp/base.json"
base=$(jq -er '.result.ir_hash' "$tmp/base.json")
"${EDITOR:-vi}" "$tmp/project/queue/operations.zorn"
"$zorn" apply "$id" "$project" --base "$base" --json > "$tmp/applied.json"
jq -e '.result | .changed == ["queue_push"] and .migrated == false and .new_gen == (.old_gen + 1)' "$tmp/applied.json"
"$zorn" call "$id" enqueue 0 --json | jq -e '.ok and .result.value == false'
"$zorn" call "$id" enqueue -1 --json | jq -e '.ok and .result.value == false'
"$zorn" call "$id" enqueue 9 --json | jq -e '.result.value == true'
"$zorn" call "$id" dequeue --json | jq -e '.result.value == {"some":202}'
"$zorn" call "$id" dequeue --json | jq -e '.result.value == {"some":-5}'
"$zorn" call "$id" dequeue --json | jq -e '.result.value == {"some":9}'
```

The capacity is part of the state layout. Changing it needs a patch with an explicit `migrate` block for `QueueState`.

## Managed editing: operator and agent

Under the managed service ([DESIGN.md §8.5.1](../../DESIGN.md#851-managed-single-cell-updates-v02-release-contract), [§10.1](../../DESIGN.md#101-v03-reproducible-multi-file-programs)), the operator and the agent work on separate copies of the project and never share a path. Only patch text crosses the agent's stream.

To run this flow with real operator and subordinate agent UIDs, use `make test-managed` from the repository root. See the [two-principal prerequisites](../managed-counter/README.md#prerequisites). The qualification launcher provisions both identities, a quota-bounded store, private paths and a connected Unix socket pair. The snippets below assume that isolation is already provisioned; do not run both roles as one user or give the agent access to the operator socket, store, or standalone runtime.

**Operator.** Use a reviewed copy at `$OPERATOR_PROJECT`. `$OPERATOR_WORK` is a fresh operator-only `0700` directory, `$STORE` is an empty operator-only `0700` directory on the quota-bounded filesystem and `$RUN` is an operator-only `0700` runtime directory with a short path. `$FD` is the operator end of the inherited socket pair, not the agent's descriptor.

```sh
set -eu
umask 077
zorn pack "$OPERATOR_PROJECT/queue.zornproj" > "$OPERATOR_WORK/work_queue.zorn"
zornd --cell work_queue --store "$STORE" --runtime-dir "$RUN" --agent-fd "$FD" \
    --initial "$OPERATOR_WORK/work_queue.zorn"
```

**Agent.** Use your own copy at `$AGENT_PROJECT`, in a `0700` workspace under your private home. `$AGENT_FD` is the inherited agent end of the connected socket pair. Save the base before editing:

```sh
set -eu
umask 077
work=$(mktemp -d "$HOME/zorn-work-queue.XXXXXX")
printf '%s\n' '{}' | zorn --json managed --fd "$AGENT_FD" source > "$work/reply.json"
jq -ej '.result.text | strings' "$work/reply.json" > "$work/base.zorn"
zorn --json check "$AGENT_PROJECT/queue.zornproj" > "$work/pristine.json"
jq -e --slurpfile saved "$work/reply.json" \
  '.ok and (.result.ir_hash == $saved[0].result.ir_hash)' "$work/pristine.json" >/dev/null
```

If the hashes differ, **stop before editing**. Reconcile your unedited project with the saved source first. A diff from the correct live text to an older project can silently undo someone else's change. If your edits already exist, compare their pristine revision, not the edited files.

For a visible change, replace the empty `work_queue.step` in your copy of `cell.zorn` with:

```text
fn work_queue.step(inout s: QueueState, _dt: f64) -> void {
    if s.len == 0usize {
        let _queued: bool = queue_push(inout s, 101);
    }
}
```

Derive and verify the patch. Compare the saved hash and copy the commit as an exact integer; not every JSON processor preserves all 64 bits.

```sh
zorn --json diff "$work/base.zorn" "$AGENT_PROJECT/queue.zornproj" > "$work/derived.json"
python3 - "$work/reply.json" "$work/derived.json" > "$work/verify.json" <<'PY'
import json, sys
with open(sys.argv[1]) as f: base = json.load(f)["result"]
with open(sys.argv[2]) as f: edit = json.load(f)["result"]
if edit["base_ir_hash"] != base["ir_hash"]:
    sys.exit("diff does not match the saved live base")
json.dump(dict(base_commit=base["commit_id"], base_ir_hash=base["ir_hash"], source=edit["text"]),
          sys.stdout, ensure_ascii=False, separators=(",", ":"))
PY
zorn --json managed --fd "$AGENT_FD" verify < "$work/verify.json" > "$work/verified.json"
jq -e --slurpfile d "$work/derived.json" '.ok and .result.ir_hash == $d[0].result.ir_hash' "$work/verified.json"
jq '.result.added_caps' "$work/verified.json"
```

`verify` reports the capability delta without building or installing anything. The edited project's declared capabilities only set the ceiling for offline `diff`; they do not grant them. Run the `prepared-submit` block [below](#prepared-handoff-zorn-prepare) on the saved `verify.json`; it also works for this manual procedure. Then inspect the queue:

```sh
printf '%s\n' '{}' | zorn --json managed --fd "$AGENT_FD" state | jq '.result.value'
```

For this edit, `added_caps` is `[]`, the receipt is `committed`, and the empty queue now holds job `101`. For a pending capability request, hand the `proposal_id` to the operator. They can [review and decide that exact request](../managed-counter/README.md#operator-runbook). If submission exits 3, keep the request and [reconcile its receipt before retrying](../managed-counter/README.md#an-uncertain-result-exit-3). Remove only `"$work"` when the edit and receipt are settled.

- A patch without added capabilities needs no operator approval. If it passes probation, its receipt has `status: "committed"`, the new `commit_id` and `generation`.
- A patch that declares a new capability, such as `caps: [log]` with `extern "C" fn zorn_log_i64`, stays `pending`. Head, grants and state stay unchanged until the operator runs `review` and then `approve` with that exact `proposal_id`. `deny` makes it terminal with `E_CAP_NOT_GRANTED`. Another nonce produces another proposal, and approving the first one does not cover it.
- A request whose pair is no longer the live head fails with `E_PATCH_STALE_BASE`, even if a same-hash repair committed in between. No receipt is recorded. Fetch one new `source` reply, reconcile the pristine project and reapply the intended edit; never just replace the commit ID.
- A manifest or a path in place of patch text is a compiler diagnostic (exit 1). The service never opens agent files.
- The service has no `pack`, `diff` or `apply`, and no entry calls. The agent observes a change through `state`, for example by editing `step`.

The managed gate also checks a stale pair after an intervening same-hash commit, a denied capability and an exact approval, and reopening the durable store. See [`tests/e2e/managed/projects.py`](../../tests/e2e/managed/projects.py).

### Prepared handoff: `zorn prepare`

> **Qualified in v0.5.0** ([DESIGN.md §10.4](../../DESIGN.md#104-v05-exact-base-managed-handoff); [release record and limits](../../tests/verification/README.md#v050-release--qualified)). The manual procedure above stays valid.

`zorn prepare` does the agent's offline steps from above in one command. It reads the saved `source` reply, the unedited copy of your project that the edit started from and your edited project. It checks the copy against the reply and derives the ordinary patch. Its output is exactly the `verify` params, or with `--nonce` the `submit` params. It has no socket and no target, writes no files and generates no nonce. It grants nothing. The operator's side is unchanged.

**Save the base and freeze the unedited copy, before editing.** `$AGENT_PROJECT` is your project directory in your private home, `$AGENT_FD` is the inherited agent end of the connected stream:

<!-- guide: prepared-save -->
```sh
set -eu
umask 077
work=$(mktemp -d "$HOME/zorn-handoff.XXXXXX")
printf '%s\n' '{}' | zorn --json managed --fd "$AGENT_FD" source > "$work/reply.json"
cp -R "$AGENT_PROJECT" "$work/pristine"
chmod -R a-w "$work/pristine"
```

Now edit `$AGENT_PROJECT`, for example the `step` change above. **Verify.** `prepare` prints the params object alone, so its output goes straight to `managed verify`:

<!-- guide: prepared-verify -->
```sh
zorn prepare "$work/reply.json" "$work/pristine/queue.zornproj" "$AGENT_PROJECT/queue.zornproj" \
    > "$work/verify.json"
zorn --json managed --fd "$AGENT_FD" verify < "$work/verify.json" > "$work/verified.json"
cat "$work/verified.json"
```

`verify.json` is `{"base_commit":…,"base_ir_hash":…,"source":…}`. `base_commit` is copied from the reply as an exact 64-bit integer. `source` is the canonical ordinary patch, not your edited program. It contains no path. `verified.json` reports the candidate `ir_hash` and `added_caps`. Verification changes nothing on the service.

**Submit what you verified.** Add only a nonce to the saved `verify.json`; do not run `prepare` on the working files again. They may have changed, and two different repairs may even have the same candidate hash. Create `submit.json` once and keep it until the receipt is terminal. If the file exists, look up its receipt instead of replacing its nonce:

<!-- guide: prepared-submit -->
```sh
python3 - "$work/verify.json" "$work/submit.json" <<'PY'
import json, secrets, sys
with open(sys.argv[1], encoding="utf-8") as f: params = json.load(f)
params["nonce"] = secrets.token_hex(16)
with open(sys.argv[2], "x", encoding="utf-8") as f:
    json.dump(params, f, ensure_ascii=False, separators=(",", ":"))
PY
zorn --json managed --fd "$AGENT_FD" submit < "$work/submit.json" > "$work/receipt.json"
cat "$work/receipt.json"
```

Place an added declaration, such as an `extern`, where the merge puts it: at the end of the last member. Otherwise the committed program orders its declarations differently from your project, and your next `prepare` from that project stops with a stale base. `zorn --json diff "$work/pristine/queue.zornproj" "$AGENT_PROJECT/queue.zornproj"` shows this as `result.reordered`. `prepare` prints only the params.

Without added capabilities the receipt is `committed` with the new `commit_id` and `generation`. With added capabilities it is `pending`. Nothing is installed until the operator [reviews and approves that exact `proposal_id`](../managed-counter/README.md#operator-runbook). Start the next edit with a new `prepared-save` **before** editing. When everything is settled, remove the directory with `chmod -R u+w "$work" && rm -rf "$work"`.

**Lost reply (exit 3, or no reply at all).** An uncertain reply is not a refusal. On a working stream to the **same store**, query first. Set `proposal_id` to `error.details.proposal_id` (or the ID on a known receipt). If no ID was delivered, the [proposal identity](../managed-counter/README.md#an-uncertain-result-exit-3) can also be computed from the retained params and cell name. This lookup cannot install anything:

<!-- guide: prepared-reconcile -->
```sh
printf '{"proposal_id":"%s"}\n' "$proposal_id" | \
    zorn --json managed --fd "$AGENT_FD" proposal > "$work/status.json"
cat "$work/status.json"
```

A known terminal receipt is the answer; poll a pending or dispatching one. If the service reports `unknown_proposal` and you **still intend to install it**, resend the retained `submit.json` unchanged. The service may then dispatch it for the first time. Do not retry with a new nonce. `prepare --nonce HEX` remains available to create submit params directly when no separate verification was reviewed.

**Stale base.** Local refusal sends nothing; a live refusal was sent but did not install the proposed edit:

- **`prepare` exits 1 with `E_PATCH_STALE_BASE`.** The unedited copy's canonical IR hash (`details.actual`) is not the saved live hash (`details.expected`). `prepare` stops before reading the edit.
- **`verify` or `submit` exits 4 with `E_PATCH_STALE_BASE`.** The live head moved. Returning to the same program hash does not restore the old commit.

In either case, preserve your intended changes separately. Reconcile the **unedited** project with current live source, run `prepared-save` on that clean base, **then** reapply the changes and run `prepared-verify`. If the head moves again, repeat from a fresh base. Never renew old params by editing their hash or commit.

`prepare` succeeding locally does not mean the base is current. Only the service decides that. The managed gate runs these blocks exactly as written, as the real agent UID: [`tests/e2e/managed/prepared.py`](../../tests/e2e/managed/prepared.py).

## One capacity literal: `with-extents/`

Growing the queue above from four to eight slots takes five edits in three members: the array type, `queue_capacity`, both invariants and the initializer. Its migration also repeats the old modulus. [`with-extents/queue.zornproj`](with-extents/queue.zornproj) has the same three members, entries and behavior, but states the capacity only in `items: [i64; 4]`:

- the operations and both invariants read the declared extent, `q.items.len` and `state.items.len`, never the number of queued jobs;
- `init` writes `items: [0; _]`, which takes its count from the field type;
- there is no `queue_capacity` helper.

The four-slot state type hash equals the v0.3 queue's (`8f1ea184…`), so either v0.3 program adopts this spelling without a migration. To resize the queue, change one line in `with-extents/types.zorn` and nothing else:

```diff
-    items: [i64; 4],
+    items: [i64; 8],
```

This changes the state layout, so the patch needs [`with-extents/migrate_capacity.zorn`](with-extents/migrate_capacity.zorn). It contains no capacity literal either. It reads the old capacity as `old.items.len`, copies the queued jobs oldest first into a `QueueState { items: [0; _], head: 0usize, ..old }` and returns it. A wrapped ring therefore keeps its FIFO order. The file is anchored to the four-slot program hash, `8ec52e8…`, so the same file serves every cell running that program.

To try it, run the `with-extents/` copy instead of the v0.3 members. Do this in the walkthrough under [Run it now](#run-it-now): replace the two `install` lines with these.

```sh
install -m 600 examples/work-queue/with-extents/queue.zornproj examples/work-queue/with-extents/types.zorn \
    examples/work-queue/with-extents/cell.zorn examples/work-queue/with-extents/migrate_capacity.zorn "$tmp/project/"
install -m 600 examples/work-queue/with-extents/queue/operations.zorn "$tmp/project/queue/"
```

Then add these commands before the subshell exits. They wrap the ring, refuse a job and resize the running cell:

```sh
"$zorn" call "$id" enqueue 303 --json | jq -e '.result.value == true'
"$zorn" call "$id" enqueue 404 --json | jq -e '.result.value == true'
"$zorn" call "$id" enqueue 505 --json | jq -e '.result.value == true'
"$zorn" call "$id" enqueue 606 --json | jq -e '.result.value == false'
"$zorn" state "$id" --json | jq -e '.result.value == {"items":[505,202,303,404],"head":1,"len":4,"rejected":1}'
base=$("$zorn" source "$id" --json | jq -er '.result.ir_hash')
sed -i 's/items: \[i64; 4\]/items: [i64; 8]/' "$tmp/project/types.zorn"
"$zorn" apply "$id" "$project" --base "$base" --migrate "$tmp/project/migrate_capacity.zorn" --json > "$tmp/resized.json"
jq -e '.result.migrated == true' "$tmp/resized.json"
"$zorn" state "$id" --json | jq -e '.result.value == {"items":[202,303,404,505,0,0,0,0],"head":0,"len":4,"rejected":1}'
"$zorn" call "$id" enqueue 707 --json | jq -e '.result.value == true'
"$zorn" source "$id" --json | jq -e '.result.text | contains("items: [0; _]") and contains("q.items.len")'
```

Without `--migrate`, `apply` refuses the edit with `E_MIGRATE_UNDERIVABLE` and leaves the cell unchanged. An agent without a live target derives the same ordinary patch offline: `zorn diff <four-slot base> <edited project> --migrate migrate_capacity.zorn`. The patch adds no capability.

[`tests/projects/work_queue/extents/oracle.py`](../../tests/projects/work_queue/extents/oracle.py) checks this project against the hand-written single-file programs [`four.zorn`](../../tests/projects/work_queue/extents/four.zorn) and [`eight.zorn`](../../tests/projects/work_queue/extents/eight.zorn), and against the independent expectations in [`expectations.json`](../../tests/projects/work_queue/extents/expectations.json):

- pinned IR hashes, state type hashes and layouts for both capacities; the only literal besides 0 and 1 is the capacity;
- the members pack to `four.zorn`, and one edited line packs to `eight.zorn`, with equal IR;
- explicit `[0; N]` and `[0; _]` have the same layout but are distinct programs;
- offline `diff` refuses the resize without a migration and derives the exact-base patch with it;
- live: the v0.3 behavioral cases at four slots, then a wrapped four-slot ring resized by the derived patch, refilled, refused and drained, and a fresh eight-slot cell;
- a self-check with wrong inputs: a duplicated `4usize` bound, and a migration that keeps the old slots and so gives the wrong FIFO order.

```sh
make build-compiler && python3 -B tests/projects/work_queue/extents/oracle.py
```

## Oracle

[`tests/projects/work_queue/oracle.py`](../../tests/projects/work_queue/oracle.py) runs the single-file program on the real standalone host. It compares each step with [`expectations.json`](../../tests/projects/work_queue/expectations.json) and covers:

- the empty queue and two enqueues;
- FIFO order and the capacity boundary;
- a refused enqueue on a full queue that keeps the queued jobs;
- draining the queue back to empty;
- the reference edit and a stale-base reapplication.

It pins the seed and edited IR hashes, and checks that the single-file formatter reproduces `expected.zorn` when given the joined members. The oracle never uses a project-aware command:

```sh
make build-compiler && python3 -IB tests/projects/work_queue/oracle.py
```

To check compatibility with an already-built v0.2.0 CLI and host, run the oracle from the v0.3 checkout with both paths set:

```sh
ZORN=/path/to/v0.2.0/zorn ZORN_HOST=/path/to/v0.2.0/zorn-host \
  python3 -IB tests/projects/work_queue/oracle.py
```

### Large prepared handoff over wire 3

Use this form on an operator-provisioned wire 3 deployment. Each invocation
negotiates on a fresh delegated stream to the same managed store. The launcher
supplies `SOURCE_FD`, `VERIFY_FD` and `SUBMIT_FD` in the order used below.
With the daemon's single inherited agent stream, the operator can reopen the
durable store with a fresh delegation between invocations.

Keep the unedited project copy before changing any member. Save the pinned
canonical source and its metadata together in a private local directory.

```sh
umask 077
work=$(mktemp -d)
cp -R "$AGENT_PROJECT" "$work/pristine"
printf '%s\n' '{}' |
    zorn --json managed --fd "$SOURCE_FD" --wire 3 source --out "$work/base.zorn" > "$work/base.json"
```

Edit your project, then prepare the patch offline. Create the nonce once and
keep the metadata and patch together until the receipt is settled. Verification
accepts those same inputs and leaves the nonce unused.

```sh
nonce=$(od -An -N16 -tx1 /dev/urandom | tr -d ' \n')
zorn --json prepare "$work/base.json" "$work/pristine/queue.zornproj" "$AGENT_PROJECT/queue.zornproj" \
    --base-source "$work/base.zorn" --patch-out "$work/patch.zorn" --nonce "$nonce" > "$work/submit.json"
zorn --json managed --fd "$VERIFY_FD" --wire 3 verify --in "$work/patch.zorn" \
    < "$work/submit.json" > "$work/verified.json"
```

After verification succeeds, submit the saved pair.

```sh
zorn --json managed --fd "$SUBMIT_FD" --wire 3 submit --in "$work/patch.zorn" \
    < "$work/submit.json" > "$work/receipt.json"
```

A stale base requires a new pinned source and a pristine project matching it
before you reapply your edit. A local `E_TRANSFER_INVALID` means the file differs
from its saved descriptor or contains invalid UTF-8. Recover the matching
artifact before proceeding. The client stages files up to 256 MiB locally.
Offline preparation allows up to 64 MiB per source snapshot or project source
set, including its library members.

If the submit reply is lost, look up its `proposal_id` with `managed --wire 3
proposal` on a fresh delegation to the same store. Use the ID from
`error.details.proposal_id` when available. If no ID was delivered, the
[proposal identity calculation](../managed-counter/README.md#an-uncertain-result-exit-3)
uses the saved metadata and the exact patch bytes as `source`. A known receipt
answers the lookup. If the ID is unknown and you still intend to submit the
edit, resend the same `submit.json` and `patch.zorn` with the original nonce.

For a pending capability grant, the operator can run `operator --wire 3 review
--out FILE` with `{"proposal_id":"…"}` on stdin. The returned `result.approval`
is the exact approval object to send under the `approval` key to `operator
--wire 3 approve` after reviewing the downloaded patch.
