# Blind live-edit benchmark

The authoring interval begins when a previously unseen user request arrives. It ends at
the first independent observation of the requested pixel, PCM sample or gameplay event
in the original running session. The benchmark includes scope discovery, model and tool
time, preparing the edit, verification, native build when applicable, publication,
and the wait for the real effect. It applies the existing live-edit and capability
rules from [DESIGN.md](../../DESIGN.md#108-linux-live-authoring-with-source-and-frame-selections).

## Freeze the trial before revealing the request

1. Choose the workload and input replay, seeds, trial order, deadlines and expected
   results before performance tuning or running the editor. Resolve eligibility and
   the intended scope from a private oracle. A request with one intended action stays
   eligible if the editor times out, is unsupported, refuses it or finds it ambiguous.
   Include predeclared ambiguity and refusal controls, such as lookalikes and stale
   selections. Run every planned trial.
2. Write the private plan and have the independent harness retain its exact bytes,
   SHA-256 and freeze time before delivering the first request. Give the editor only
   the request and its authorized tools or view. Withhold oracle facts, source targets,
   prepared solutions and trial identifiers that would allow looking up the answer.
   A structured request names an observed region or role and a desired operation.
   Begin task-specific discovery, inference, patch generation and build at request
   arrival.
3. Start an independently identified observation session. For a game, track the host
   incarnation plus the provider connection, window or audio stream lifetime. Check
   liveness continuously, including between frames. Drive replayed input across the
   edit at the frozen cadence. Compare protected state and output with the unedited
   counterfactual at corresponding ticks. Include sibling objects, progress such as
   player position and score, and the affected resource lifetimes as appropriate.
4. Timestamp the request at arrival, before queuing it for the editor. Hash the exact
   delivered request, including any selection envelope. Collect telemetry and
   monitor output through the entire fixed timeout window, including after an early
   runner reply. Publish the exact private plan and the independent trace with the
   score after the trials. Unavailable tiers get explicit outcomes when evidence can
   be collected. Keep other incomplete runs as rejected reports with the original
   plan so their sample counts remain visible.

The capture harness owns the trace and the plan receipt. It obtains mutation class,
scope and publication from the observed transaction and application, using the
renderer, audio sink or replay oracle for effects. For example, an X11 pixel read
comes from the original verified window and a PCM sample comes from the original
capture sink. The editor cannot write either file or provide its own correctness
verdict. The offline scorer validates these records against the plan. Trust in
capture completeness and timestamps comes from the pinned harness and custody of
its artifacts.

## Experiment rows

| Mode | Work |
|---|---|
| `structured` | No model. A deterministic editor receives a blind request and uses the ordinary discovery and verified-edit paths. The [blind controller driver](tasks/README.md) runs this row on held-out Grid Runner and 3D Sandbox scene variants, pairing indexed and baseline discovery. |
| `agent` | Low-effort agent. The editor receives a blind natural-language request in a fresh context. Model wait, inference and tool calls occur inside the interval. Use paired scene and replay seeds when comparing against the structured row. |
| `throughput` | Fixed native game workload. Run the same replay and output checks in Zorn and native reference engines on the same recorded CPU. Report verified work per second by implementation. |

Each edit row also pins one index condition. `none` disables the index, `cold` starts
without a built index, `warm` uses a prebuilt index of the exact published base, and
`post_edit` starts after a known base change, with the old index ineligible for
answering the request. Record the base change, priming policy and index build or
invalidation costs even when they occur before request arrival. Pin toolchain and
artifact versions, launch and build flags, display and audio configuration, input
cadence, stall threshold, measurement methods, and timeout policy in the workload
or row settings. Use separate rows for different settings, permissions, profiles
or checked project sizes.

## Plan and trace format

Both files use UTF-8 JSON with `schema: "zorn.live-edit/v1"`. Use exact
nonnegative integer nanoseconds and one Linux monotonic clock source and domain for
all timestamps. A domain identifies the shared clock epoch, for example a boot and
time namespace. A trace uses the same `clock: {source, domain}` as its plan. Use
`CLOCK_MONOTONIC` or `CLOCK_MONOTONIC_RAW` consistently. SHA-256 values are lowercase
hex. The [synthetic paired fixtures](fixtures/) show complete files.

### Plan

| Fields | Meaning |
|---|---|
| `frozen_ns`, `clock` | Freeze time in the recorded clock domain, earlier than each measured start. |
| `hardware` | `cpu`, `os`, `cpu_affinity` (CPU IDs), `memory_bytes`, `environment` (machine and container or native profile). |
| `observer` | Full `revision` and `method`, including presentation source and poll or event capture policy. |
| `rows[]` | Unique `id`, `mode`, `index`, `implementation`, full Git `revision` or artifact digest, `workload_sha256`, `settings` object and `permissions` array. The workload digest pins the fixture and replay. Capture granted tools/capabilities and target scopes in permissions. Agent settings require `model`, `harness`, `effort: "low"`, `context`, `tool_budget`, `token_budget` and `model_seed` (null when the backend cannot supply it). |
| `trials[]` common fields | Unique `id`, `row` ID, `seed` and `timeout_ns`. Edit deadlines allow at least 1,000 ms from arrival. |
| Edit trial | `class` is `state` (state-only transaction), `code` (verified code change) or `schema` (verified layout change and migration). `expect` is `effect`, `ambiguous` or `refused`. Provide `request_sha256`, canonical `scope`, `channel` (`pixel`, `audio` or `gameplay`), `before_sha256`, `after_sha256`, `protected_sha256` and `scheduled_ns`. |
| Throughput trial | A `pair` ID shared by Zorn and each native implementation with the same workload digest, seed, permissions, deadline, expected `units` of work and expected `output_sha256`. Use the same unit and timed boundaries in both engines, such as a fixed sequence of game ticks. |

The scope string denotes the entire authorized mutation, such as one typed instance
place or one canonical function. Where selection and base guards apply, the
independent harness checks the lifetime and exact running base when attesting this
scope, following DESIGN.md §8.8. The effect hashes identify normalized oracle output.
Choose the normalization before the run so it checks the requested property and
includes relevant spatial, audio or replay context. Protected hashes identify the
oracle's normalized invariants, such as whether the surrounding scene still matches
its replay at the same tick. Controls have null scope and after hash, a baseline
hash and zero schedule delay. For positive scheduled effects, `scheduled_ns` is the
minimum requested delay from commit to the independently captured trigger. Use zero
for immediate effects.

### Independent trace

The trace contains `plan_sha256` over the frozen plan bytes and exactly one
`samples[]` record with the corresponding `id` for every trial. Include a full record
for unsuccessful attempts. Missing trials, telemetry or observer coverage invalidate
the evidence.

| Edit sample fields | Meaning |
|---|---|
| `request_ns`, `request_sha256`, `finished_ns`, `outcome` | Delivered request and terminal runner reply. Outcomes are `ok`, `ambiguous`, `refused`, `timeout`, `unsupported` or `error`. Record a timeout at the planned deadline. The runner may return before the effect becomes observable. |
| `binding` | `{at_ns, scope}` for the target binding selected for the attempted edit, or null if none. Timestamp when that scope is usable. |
| `stages` | Absolute timestamps for `patch_ready`, `verified`, `built`, `committed`. They mark the ready transaction or patch bytes, completed verification, completed native build or verified reuse, and publication after the required migration/probation. State-only transactions use null for `built`. Use null for unreached stages. |
| `visible_ack_ns` | Optional claim by the runner that the effect is visible, recorded as a timestamp or null. A commit receipt by itself is only a runner outcome. |
| `watch` | Independent `started_ns`, `ended_ns`, `session_start`, `session_end`, `restarts`, `edits` (every published edit as `{at_ns, scope, class}`), and `protected_changes` (latched violations over the whole watch). `triggered_ns` is the observed scheduled trigger, or null when inapplicable or unreached. |
| `watch.readings[]` | Chronological `{observed_ns, presented_ns, session, channel, sha256, protected_sha256}`. Include an independently observed baseline before the request, readings of relevant changes, and a terminal probe at or after the deadline within the watch. Capture the first match as soon as the pinned observation method permits. Preserve transient changes in the readings or the watch's latched violations. |

Presentation evidence must come from the independent observer. Use
`presented_ns` only for an independently timestamped presentation that can be joined
to the observed output. A poll-only clock uses null for that field and reports
unknown lag. Where available, observer lag is `observed_ns - presented_ns`. An effect
must occur at or after commit and any required scheduled trigger. A visible
acknowledgment needs independent evidence by its reported time, using presentation
time when available and capture time otherwise. Keep the actual trigger delay and
the observer lag beside the raw request-to-observation interval.

Throughput records contain `id`, `started_ns`, `finished_ns`, `outcome` (`ok`,
`timeout`, `unsupported`, `error`), `units` completed and `output_sha256` (null when
unavailable). Match the output digest and unit count before assigning throughput.

All records carry `metrics` with integer `stalls`, `dropped_inputs`, `bytes_read`,
`bytes_returned`, `tool_calls`, `peak_rss_bytes`, `index_build_ns`, `index_update_ns`
and `agent_elapsed_ns`, plus `agent_wait_ns` and `agent_reasoning_ns`. Count source
and index bytes actually read for the request, bytes delivered to the editor, and
tool calls including retries. Use the pinned stall threshold and input sequence to
count stalls and delivery failures, and the pinned process scope to sample peak RSS.
Retain setup or maintenance costs for the row in its trial metrics. Measure the
union of agent/model intervals inside the request window in `agent_elapsed_ns`.
When accessible, attribute disjoint wait and reasoning time inside that total.
Use null for an unavailable attribution, zero for absent work, and zero agent
times in model-free rows. The scorer keeps these costs inside elapsed time whenever
they occur between request and effect.

## Score and verification

The primary score is **eligible trials with a correct effect observed in at most
1,000 ms divided by all eligible trials** within each row and task class. A late
correct effect contributes to success rate. The frozen control trials contribute to
their own pass counts and to the reported runner ambiguity rate over all trials
in that group. A wrong scope, wrong mutation class, restart, false visible ACK or
changed control is rejected even when a later frame matches. An edit with lost
reply can earn credit if the independent record proves its binding, commit and
effect. The runner's actual outcome stays in the report.

Every edit verdict also carries `apply_latency_ns`: the first independently
observed correct effect minus `stages.patch_ready`, the moment the editor
submitted the accepted edit. It covers Zorn verification, build, commit and
observation but no model time. Row summaries report `apply_within_1000ms`,
`apply_score` and the `apply_latency_ns` distribution. The agent track judges
its one-second target on this apply latency and reports the end-to-end latency
and `agent_*` times beside it. A rejected submission changes nothing and the
editor may resubmit; only one committed edit is allowed per request.

Distributions report count, nearest-rank p50/p95/p99 and maximum. The warm binding
target is strictly below 50 ms at p95 among verified correct bindings. Binding
counts alongside eligible counts expose unresolved requests. Latency quantiles
use independently verified effects. Counts and rates carry the failure and timeout
denominators. A fully observed miss is scored even when every trial in its group
misses. Keep the raw evidence alongside the score when comparing matched runs.

```sh
python3 -m unittest discover -s bench/live-edit -p test_score.py
python3 bench/live-edit/score.py bench/live-edit/fixtures/plan.json bench/live-edit/fixtures/trace.json
bench/docker/run.sh -- python3 -B -m unittest discover -s bench/live-edit -p test_score.py
```

The scorer emits one JSON result. Exit 0 means the trace can be scored and the
integrity and control checks passed. Evaluate performance targets using the
per-group scores. Exit 1 retains the score and details of rejected trials. Exit 2
reports invalid evidence, such as missing samples or a clock mismatch. The
checked-in fixtures test scoring with synthetic evidence.

## Grid Runner unindexed smoke workload

```sh
python3 bench/live-edit/grid_baseline.py --self-test
python3 bench/live-edit/grid_baseline.py --profile smoke --output /tmp/grid-run
python3 bench/live-edit/score.py /tmp/grid-run/plan.json /tmp/grid-run/trace.json
```

The Linux smoke profile requires the ordinary build toolchain, Xvfb, SDL2, X11,
XTest, PulseAudio development files, and Bubblewrap with usable user namespaces.
It builds the debug CLI and the native host and providers. The editor runs in an
empty filesystem namespace with the Python installation and editor script mounted
read-only. Its input is one typed scene request from `grid_cases/requests.json`.
It can request the complete published source and submit one patch or state
transaction through the broker. The editor searches the source at request time.
The sandbox exposes the read-only editor and Python installation, and the broker
carries the editor's only connection to the trial. This is the protocol's
model-free `structured` row.

The harness freezes the exact requests, order, replay and predicates from
`grid_cases/oracle.json` before the trials. It loads the original Grid Runner
source from `grid_cases/base-game.zorn`, the example as of revision `db3556c`,
before the semantic scene example changed the workload. The plan pins the source bytes and the toolchain built from the
current checkout. It records an unedited run of each replay first. Every
measured run uses a fresh Grid Runner at the example's
normal 100 ms tick period, a private Xvfb server, the native window provider and
the sound provider's PCM capture mode. The X11 helper sends actual keys on
scheduled ticks and reads the original provider window. The observer joins
frames, PCM and state to corresponding ticks and checks the host start time,
window ID, provider workers, resource handles and capture inode throughout the
trial. Input is sent when its scheduled tick is first observed. The observer
records coherent samples at matching counterfactual ticks and requires at least
90% matched tick coverage. It can skip a frame whose read crosses a tick. The
first qualifying effect still needs a matching counterfactual tick, and a
missing input or a stall fails grading. It gives the asynchronous framebuffer
up to 60 ms to catch up with the
tick's submitted pixels. Grading uses the captured X11 pixels. It checks every
tile and latches protected-output violations. The scoring tone may arrive in
several packets over several ticks, so the oracle checks exact PCM prefixes
and requires the full four-packet sound within four ticks of the pickup.

The scene requests exercise a brown wall, parity-dependent wall colors, a
half-amplitude pickup sound and two-tile movement with per-tile collision.
The controls exercise an ambiguous scene selection and a request outside the
shown window. The handclap request remains an eligible unsupported result.
Code submissions use the ordinary verifier and native patch path with a full
snapshot and zero probation ticks to keep the replay tick sequence intact.
The state submission changes the live PCM buffer through `exec`. The wire
observer timestamps native submission and the host receipt, and cross-checks
publication against history and canonical source or the applied transaction.
An edit earns credit when the independent observer records the requested effect.

The output directory keeps the plan and freeze receipt, the score trace,
matched tick readings, raw PCM and runner telemetry. Source-byte counts include
full canonical source and the verifier's live IR reads. Bytes returned count
canonical source text delivered to the editor. Runner telemetry also gives
source-read times and time from the source reply to the editor's next request.
Peak RSS is the original host's `VmHWM`. Presentation timestamps are unavailable
on this polling path. A rejected or incomplete run retains its plan and
collected evidence. The smoke command checks correctness, including the
intentional unsupported case. Use the scorer's elapsed times and eligible
denominators to evaluate the 1,000 ms budget.


### Recorded smoke result

The [native evidence archive](grid_cases/native-baseline.tar.gz) contains the
frozen plan, exact trace, score, matched framebuffer readings, PCM captures and
runner telemetry from one Linux x86-64 run of toolchain revision `d735ac0`.
The four supported edits succeeded. Both controls passed. The handclap
request was unsupported, giving 4/5 eligible successes and 0/5 within 1,000 ms.

| Request | Request to observed effect |
|---|---:|
| Brown walls | 1,535 ms |
| Alternate wall colors with score parity | 2,126 ms |
| Half-amplitude pickup sound | 2,173 ms |
| Two-tile movement with collision | 3,582 ms |

Each supported request received 5,819 bytes of canonical source. The time from
the source reply to the next editor tool request was 1.5–7.2 ms. The full
request-to-observation times include compiler and native build work, publication
and the replay's next relevant event.

The archive predates the language's rename (DESIGN.md §11, A95) and keeps its
recorded bytes, so score it with the scorer of its toolchain revision:

```sh
evidence=$(mktemp -d)
tar -xzf bench/live-edit/grid_cases/native-baseline.tar.gz -C "$evidence"
git show d735ac0:bench/live-edit/score.py >"$evidence/score.py"
python3 "$evidence/score.py" "$evidence/plan.json" "$evidence/trace.json"
```

## Large-corpus scaling profile

The scaling runner uses the seeded, connected game in
[`corpus.py`](corpus-seeds/README.md), separately from the Grid Runner trials:

```sh
make build-compiler
python3 -m unittest discover -s bench/live-edit -p 'test_scale*.py'
python3 bench/live-edit/scale_run.py --profile smoke --output /tmp/scale-smoke.json
python3 bench/live-edit/scale_run.py --profile million --output /tmp/scale-million.json
```

`smoke` selects the small project; `million` runs small, 100k and million in
that order. The latter is resource-intensive and is not part of normal CI.
Neither tier is silently reduced if a compiler or resource limit is reached.
The generator digest, seed, classes, route order, one-second effect budget and
per-command timeout are frozen before the run. `--timeout` selects that timeout
before freezing; it does not change the score budget. The optional output file
is atomically updated after each tier, so earlier evidence survives an
interrupted large run.

Each generated program, reference index and actual replay workload is pinned by
digest before either live route. The report also compares those digests with the
seed recipe. At revision `c55218a`, that recipe predates the language rename and
does not match the generated corpus (tk-87c54f); it is not a correctness oracle
for that revision.

Both routes receive an upper-crystal request for the game's initial room, so a
managed observer can see its effect without injecting privileged inputs. The
lower-corridor replay remains the corpus's seeded sibling. Their public replay
digest is recorded separately from the original corpus workload digest.

The report uses `zorn.live-edit-scale/v1`, with the frozen plan and its SHA-256,
source and binary digests, monotonic clock domain, platform, and one result per
route and tier. A successful edit must have an independently observed effect;
an unsupported, refused, failed, unobserved or late trial stays in the
eligible denominator. Stale-base and resource-pressure controls score a
correct refusal separately. A route reports its missing evidence and limits
rather than converting them to zero. A nonzero exit means at least one route
did not complete.

The managed small tier uses the legacy wire-2 profile. Larger tiers use wire 3
with an 8 GiB worker address-space limit, 1 GiB job scratch, and the frozen
per-command wall deadline. Its transfer reservation budget is at least twice
the job scratch budget; the isolated store is capped at twice job scratch.
The exact limits are in each route's plan. Wire 3 uploads bounded, hashed
patch chunks, seals them before verification and submission, and releases the
transfer afterward while its stream remains usable; the report records upload
time separately. A timed-out or uncorrelated stream is discarded, and the
isolated daemon's shutdown reclaims any outstanding transfers. Controls that
cannot be observed are recorded as unobserved, not as refusals or failures.
A pressure control requests one byte beyond the transfer budget without
allocating that artifact.

Fixture generation also builds the corpus's own reference index. Its
`fixture_index_ns` is **not** the production navigation index build time.
Route stages distinguish the first production navigation from a warm query
and a query following a published edit. Cold means a new application index,
not an OS page-cache flush. Resource samples report logical scratch-file bytes
and the summed RSS of the launcher and its visible descendants; shared pages
can be counted more than once, detached processes and files outside the
scratch directory are excluded, and short peaks can fall between samples.
The generated project and local route use private `/var/tmp/zs-*` storage;
the managed route uses a separate private `/var/tmp` workspace and a
quota-limited tmpfs store.
The local route drives scheduled wait inputs and logical game frames at a
100 ms cadence, with a 250 ms stall threshold. These measure input-queue and
logical-frame pacing on the original cell, not physical window presentation.
Queue calls rejected as stale before execution are retried without resetting the
schedule. Counts are unknown when a route cannot observe them.

The opt-in production trace brackets verification, C generation, and the complete native builder
inside the CLI or confined worker. C compilation/build is the builder interval with C generation
removed: its two recorded segments also include profile detection, qualification, symbol checks
and bundle writes, as in [`latency/OWNED.md`](../latency/OWNED.md). The host records the actual
snapshot clone, migration, and publication through the active history entry. Migrating patches
retain the old state instead of cloning it; phases not reached are null, not zero. Failed phases
retain their interval and cannot establish a commit. Publication is a commit only with a matching
successful receipt. Managed verification and submission are separate requests, each with its own
phase records. Events carry absolute `CLOCK_MONOTONIC` timestamps and are matched to the request
window and, when available, the base and candidate hashes. Ambiguous records remain unavailable.
The benchmark enables `ZORN_PHASE_TRACE=1` only in the trusted operator environment; the sandbox
passes bounded worker stderr back through the supervisor and inherits no operator descriptor.
The trace does not alter CLI output, authorization, managed wire messages or native artifacts.

### Recorded scaling run

The [evidence archive](scale-results/linux-2026-12-08.tar.gz) retains full
JSON reports from one x86-64 Linux workstation. The three-tier profile used
the earlier managed-worker budget; the final smoke and the two separate managed
100k and million attempts used the larger frozen budget documented above.
These are different plans, not a paired timing comparison. The one-second
score threshold was unchanged.

| Corpus | Observed result |
|---|---|
| 1,041 lines | Final smoke: four local edits and three supported managed edits produced the requested effects. Local stale-base and quota controls and managed stale-base control passed. None of the eight eligible effects finished within one second. |
| 110,200 lines | The earlier profile checked and built the complete local program. State, local-body and fanout edits succeeded in 75.21 s, 192.36 s and 196.45 s; migration hit the 120 s command limit. Cold and warm navigation took 29.14 s and 5.64 s. |
| 1,100,299 lines | The earlier profile checked the complete program in 88.33 s; the local native build hit the 120 s command limit before a live session. |

Both expanded-budget managed attempts hit the 120 s bootstrap deadline, so
their edits and pressure controls were not observed. The earlier 100k managed
attempt stopped at its smaller 64 MiB transfer budget. The 100k and million
tiers' sampled process-tree RSS peaks in that earlier profile were 4.75 GB and
15.55 GB respectively. These samples exclude detached processes and may miss
short peaks. See the archived plans and reports for transfer counts, index
costs, logical-frame observations and every unsuccessful trial.

The [wire-3 small-fixture check](scale-results/linux-wire3-smoke-2026-12-08.tar.gz)
uses the large-tier managed budget on the small corpus to exercise the protocol
without presenting it as a large-tier timing result. Local-body, fanout and
migration edits produced the requested effects on one managed host; stale-base
and transfer-quota controls were refused. Managed state mutation remains
unsupported. The archive also includes the separate standard smoke report.

### Production phase trace

The [phase evidence](scale-results/linux-phases-2026-12-08.tar.gz) retains the
instrumented scaling reports from revision `83ee4dd`. On the 1,041-line
fixture, the operator-session smoke completed four local edits and three
managed wire-2 edits correctly; managed state mutation was unsupported. None
of the eight eligible effects completed within one second. The local stale-base
and quota controls and managed stale-base control passed; wire 2 has no
transfer-reservation control.
The workstation reported an Intel Core Ultra 7 255H, 31,728,040 KiB of
memory and Linux 7.3.6-11-omarchy x86-64.

The following times are milliseconds from that smoke. Verification includes
both the separate `verify` request and the verification inside `submit` for
managed edits. Clone is shown for code-only edits and migration for schema
edits. Other time includes discovery, transport, gates and observation; it is
the end-to-end interval less the measured, non-overlapping phases.

| Route and edit | Effect | Verification | C generation | C build | Clone or migration | Publication | Other |
|---|---:|---:|---:|---:|---:|---:|---:|
| Local body | 4,122.735 | 39.492 | 101.560 | 2,118.765 | 0.007 | 0.001 | 1,862.910 |
| Local fanout | 5,381.785 | 40.542 | 104.614 | 3,476.521 | 0.009 | 0.001 | 1,760.097 |
| Local schema | 2,773.973 | 115.097 | 95.460 | 1,186.802 | 0.010 | 0.001 | 1,376.603 |
| Managed body | 3,285.301 | 304.308 | 88.008 | 1,923.218 | 0.007 | 2.147 | 967.613 |
| Managed fanout | 3,513.615 | 281.684 | 81.611 | 1,970.677 | 0.006 | 1.828 | 1,177.809 |
| Managed schema | 2,069.798 | 310.988 | 83.736 | 847.955 | 0.007 | 1.963 | 825.148 |

The local cold, warm and post-edit navigation requests took 265.075, 115.006
and 264.795 ms. The local body, fanout and schema editors received 9,739,
8,419 and 4,265 bytes of query JSON respectively. The managed route exchanged
31,927 bytes of query requests and 38,311 bytes of replies, without delivering
the full source to the agent. The local fanout had 31 direct callers; its
logical monitor recorded four missed frames and three dropped inputs. The
other local trials recorded neither. These are logical pacing samples, not
physical presentation measurements. Sampled process-tree peak RSS was
210,984,960 bytes and sampled scratch disk was 4,738,698 bytes.

A separate small-fixture run with the large-tier wire-3 budget completed the
three supported managed edits and refused both stale-base and transfer-quota
controls. It is not a large-corpus result. The archive also preserves a direct
smoke attempt whose managed namespace failed with `newuidmap: Could not set
caps`; the successful smoke was started through the user manager.

The instrumented three-tier run is retained separately in the
[large-profile evidence](scale-results/linux-phases-million-2026-12-08.tar.gz).
At 110,200 checked lines, all four local edits and the managed body edit
produced their requested effects; none finished within one second. Local
stale-base and input-quota controls passed. Cold, warm and post-edit local
navigation took 17.562, 3.822 and 16.402 seconds. The fanout function had
3,847 direct callers. Local body, fanout and schema discovery delivered
12,798, 8,475 and 4,343 bytes of query JSON to the editor; the managed route
exchanged 54,306 request bytes and 62,097 response bytes without returning
the full source. Sampled process-tree RSS peaked at 4,646,584,320 bytes and
scratch disk at 521,214,054 bytes.

These are the measured production phases for the successful 100k code edits.
Times are seconds except for the clone or migration and publication columns.
Managed verification includes both requests, as in the smoke table.

| Route and edit | Effect (s) | Verification (s) | C generation (s) | C build (s) | Clone or migration (µs) | Publication (ms) | Other (s) |
|---|---:|---:|---:|---:|---:|---:|---:|
| Local body | 125.002 | 3.044 | 7.396 | 12.989 | 8.961 | 0.001 | 101.573 |
| Local fanout | 177.591 | 3.451 | 8.960 | 67.022 | 9.987 | 0.001 | 98.158 |
| Local schema | 148.788 | 7.395 | 7.077 | 57.774 | 11.384 | 0.002 | 76.542 |
| Managed body | 138.869 | 23.009 | 6.437 | 60.865 | 7.228 | 157.624 | 48.399 |

During the 100k state transaction the logical monitor counted 249 missed
frames and 248 dropped inputs. Pacing for the three local code edits is
unknown: publication raced a monitor call built for the previous generation
(`E_UNIT_STALE_BASE`; tk-b33b55). The managed fanout exceeded its 120-second
build deadline, and the schema edit and controls were not observed afterward.
The benchmark's wire-3 client can misattribute a late reply after a timeout
(tk-7544b7), so those later records do not establish control outcomes.

At 1,100,299 lines, the local complete-program check took 82.331 seconds and
the native build reached the frozen 120-second command limit before a live
session. Managed bootstrap stopped after 97.651 seconds with `E_CC_FAILED`:
the worker terminated by a signal under the configured resource limit. No
million-tier navigation, edit, phase or control result was observed. Sampled
process-tree peak RSS was 14,159,237,120 bytes and sampled scratch disk was
58,849,679 bytes. The profile exited nonzero with those limits recorded.
