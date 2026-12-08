# Natural-language Grid Runner agent protocol

This workload uses the same seeded Grid Runner variants, capture, replay and
independent grader as the [blind typed-input driver](../tasks/README.md). The
agent receives a normal scene request rather than a typed operation. It must
identify the intended change, discover the relevant running program facts and
submit a verified edit. A fresh agent context is required for every trial;
never carry messages, tool results or inferred solutions between trials.
```sh
python3 -m unittest discover -s bench/live-edit -p test_agent_run.py
python3 bench/live-edit/agent_run.py --profile low-effort --game grid
python3 bench/live-edit/agent_run.py --profile low-effort --game grid \
  --backend http://127.0.0.1:11434 --model qwen3.5:4b --output /tmp/agent-run
```

The second command reports `unavailable` unless an explicit backend and model
are supplied. The third opts into Ollama inference. A hosted endpoint receives
the skill, scene request and any source or tool results requested by the model;
use one only when authorized to disclose them. Endpoint URLs cannot contain
credentials. The runner does not store raw model conversations.

The default series has two repetitions per case, one development and one
fresh held-out scene, a six-second deadline, and typed floor, skill-only,
cold-index and warm-index rows. `--cases`, `--seeds`, `--held-out`, `--repeat`,
`--timeout-ms` and `--rows` select a new series; retain its frozen settings
when comparing results. Development uses wording 0/1 and held-out scenes use
wording 2. A scored run can fail its controls: that is an observed failure,
not an unavailable backend.


## Hosted harness row

`--harness-row claude-code:claude-haiku-5-5:warm` runs Claude Code in a fresh
session per trial, at low effort, with only the `live_edit` MCP tools (the
broker's `inspect`, `source`, `query`, `call`, `state`, `exec` and `patch`).
This is the reported agent track; another model never replaces it. Without
`--timeout-ms` its per-trial deadline is `low_effort_agent.timeout_ms` of
[the reference profile](../reference-profile.json), 120 s, because one hosted
tool loop takes seconds per model call. The observer still covers the whole
window. The `call` tool names the scene's `pick` and `tiles` frame-view
entries. A rejected `exec` or `patch` changes nothing, and the agent may fix it
and resubmit until one edit commits. The token budget of 524,288 counts input,
cache reads, cache writes and output of every model call. Each trial's
`runner.json` keeps a tool journal (tool, timing, Zorn error code and message,
never submitted text) and the harness's API time as `agent_wait_ns`. The
one-second target is judged on `apply_latency_ns`, from the accepted
submission to the first observed effect; agent time is reported beside it.

## Workload

The harness imports `workload.py` with the `tasks` directory on Python's module
path. `natural_requests(variant, base, paraphrase)` returns a request for every
original scene case and the additional vertical movement case. Deliver only the
selected value, consisting of the observed `frame` and natural-language `task`;
the dictionary key is private. Wording 0, 1 and 2 are distinct; choose and
freeze held-out wording before running, without disclosing the other templates
to the agent. Frame coordinates are tile coordinates, and colors are RGB hex.
The original frame label and exact base still govern selection and staleness.

`extend_gold(variant, original_gold)` copies the private expectations and adds
the new case. `mixed_replay(ticks)` supplies its fixed tick/key pattern, repeated through the trial.
Use `grade_variant(variant, case)` for grading that case; it changes only the
edited vertical movement expectation, not the unedited counterfactual. Run the
same replay against the original session and its reference. The mixed replay
exercises both directions of both axes and a boundary, without collecting a
pickup in the reference. The edit must check each traversed tile and preserve
the game state; a uniform two-tile movement edit is not equivalent.

## Isolation and opt-in

Freeze the plan, seeds, requests, replay, permissions and deadlines before
revealing requests. The agent sees only the selected ordinary request and results
of authorized tools. Route tool calls through `driver.Broker`; do not expose
private gold, grading data, case keys, fixture or source paths, predefined
solutions, other requests, backend credentials or private prompts to the model.
The runner and model must not be able to write the observer's evidence. Keep
credentials out of artifacts and redact private prompts rather than saving raw
model messages indiscriminately.

Model/backend execution is explicit opt-in. If no backend is configured or
available, report the agent tier as unavailable, not a successful trial and not
a deterministic substitute. Record failed, timed-out, refused and unsupported
attempts as such; never silently drop them or retry based on their outcome.
Report the model, low-effort setting, harness, context policy, token and tool
budgets, seed when supported, permissions and index condition alongside results.

## Evidence and comparisons

The independent host captures the original window, audio and typed state at
matching ticks, along with publication history and input events. The existing
grader reconstructs expected frames, movement and audio and compares protected
state against the unedited reference; the model's claimed outcome is not a
correctness verdict. Include observation and commit-boundary handling across
the full deadline, including after an early reply, as specified by the
[benchmark protocol](../PROTOCOL.md).

Report eligibility and success by class and control outcome, plus unavailable
and incomplete trials. Record end-to-end request-to-observed-effect latency,
binding and publication stages, tool calls, bytes read and returned, index
build cost, stalls, dropped inputs, retries and peak host memory where available.
Keep the frozen plan and independently captured trace for scoring; ensure any
published artifacts contain neither credentials nor raw private prompts.

The existing deterministic controller is a separately labeled **typed-input
no-model floor**. It is not a natural-language agent and its fixed vocabulary
is not equivalent to this workload. Compare paired scene seeds, replays,
permissions, index conditions and capture settings where applicable, while
reporting input and context differences and the additional novel rule explicitly.

## Recorded low-effort series

[Raw evidence and the exact runner](agent-run-evidence.tar.gz) contain the
frozen plan, independent trace, score, replay captures and per-trial telemetry.
SHA-256: `662b50cd05a89d04cf522be983a825836a4124e316a0c55db33541e3510f9f25`.
On 2026-12-08, Ollama 0.40.18 and `gemma3:1b` ran two repetitions on
development seed 1 and held-out seed 363901095, with a four-second deadline.
Only the ambiguity control and novel vertical movement rule were selected.

| Row | Novel rule success ≤1 s | Ambiguity controls passed | Outcomes |
|---|---:|---:|---|
| Typed no-model floor | 0/4 | 4/4 | Four novel rules unsupported |
| Skill only | 0/4 | 0/4 | Seven timeouts; one incorrect `ok` |
| Warm index | 0/4 | 0/4 | Seven timeouts; one error |

No agent edit was independently observed. The score is therefore rejected on
the failed controls; this is a measured failure, not a successful benchmark.
For timed-out calls the recorded runner reported token and byte totals as null
even if earlier calls completed. Later runs retain the known partial totals.

```sh
mkdir /tmp/agent-evidence
tar -xzf bench/live-edit/prompts/agent-run-evidence.tar.gz -C /tmp/agent-evidence
python3 bench/live-edit/score.py /tmp/agent-evidence/plan.json /tmp/agent-evidence/trace.json
```

## Recorded Haiku series

[The evidence](../../../tests/verification/live-edit/haiku-agent-rerun/) holds
the frozen plan, trace, score, per-trial `runner.json` and the
[raw captures](../../../tests/verification/live-edit/haiku-agent-rerun/raw-evidence.tar.gz)
(SHA-256 `5a132e28aa19c8b30fc5f5279e63feefd1507d4dcd093801aa2d262fe51890ac`).
On 2026-12-08, Claude Code 2.1.337 ran `claude-haiku-5-5` at low effort, one
fresh session per trial, warm index, seed 1 and a 120 s deadline, at revision
`f97d9b3`. The score is accepted.

| Case | Outcome | Apply latency | End-to-end | Agent elapsed / API wait | Model calls |
|---|---|---:|---:|---:|---:|
| `wall_color` (state) | correct effect | 185 ms | 7.00 s | 9.17 s / 9.11 s | 4 |
| `vertical_dash` (code) | correct effect | 761 ms | 7.21 s | 7.85 s / 7.52 s | 3 |
| `ambiguous_region` (control) | `ambiguous`, no edit | — | — | 5.36 s / 5.09 s | 2 |

Both eligible edits were independently observed within 1,000 ms of
submission (2/2) and the control passed (1/1), with no stall, dropped input,
restart or tool error. No end-to-end interval was within 1,000 ms (0/2): the
model time dominates it. Agent elapsed time also covers Claude Code start-up
and the final reply, so it can exceed the end-to-end interval.

The tk-09ee38 run with a 6 s deadline (`haiku-agent/`) timed out in all three
trials. Three development runs at 120 s are kept in `development/`: the first
passed only `wall_color` (ambiguity missed; the dash stopped at the token
budget after its rejected patch blocked resubmission); the second passed
`wall_color` and the control, but all six dash patches failed to parse; the
third committed a correct dash that the grader rejected as `wrong_scope`
because it added a helper function.

```sh
python3 bench/live-edit/score.py tests/verification/live-edit/haiku-agent-rerun/plan.json \
  tests/verification/live-edit/haiku-agent-rerun/trace.json
```
