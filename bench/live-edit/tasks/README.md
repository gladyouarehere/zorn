# Blind no-model controller on held-out Grid Runner scenes

This benchmark tests whether the platform resolves and applies a bounded edit
vocabulary without a model. A deterministic client receives a typed request,
finds the owner using ordinary program facts, and submits one verified edit. Only
the independent harness and grader see the private gold, which includes target
names, scopes and expected outputs.

```sh
python3 -m unittest discover -s bench/live-edit -p test_blind_driver.py
python3 bench/live-edit/driver.py --game grid --profile smoke
python3 bench/live-edit/driver.py --game grid --profile smoke --output /tmp/blind-run
python3 bench/live-edit/score.py /tmp/blind-run/plan.json /tmp/blind-run/trace.json
```

The smoke profile runs one development seed and one held-out seed in three paired
rows, with eleven requests each, giving 66 trials. It takes about 15 minutes on an idle host and 25 minutes on a loaded one. The `full`
profile adds a development seed and two held-out seeds. `--seeds` replaces the
development seeds, `--held-out N` sets the number of fresh seeds, and `--rows` selects
rows. Requirements match the [Grid Runner smoke workload](../PROTOCOL.md#grid-runner-unindexed-smoke-workload).

## Scenes and held-out seeds

[`grid_scenes.py`](grid_scenes.py) turns a seed into one variant of
`examples/grid-runner/game.zorn`. Each variant renames the cell, types, fields, enum
variants and functions. Its divider column, pickup columns and colours are
different, and comments are removed because the canonical source keeps them. Every
variant has a wall/pickup lookalike, so a colour-only resolver cannot tell the two
apart. The pickup colour equals the wall colour or differs from it by 2 in one
channel. Only the frame-classification interface keeps its spelling: the
`pick`/`tiles` entries and their result types. It stands in for a §8.8 frame view.

The driver takes held-out seeds from the kernel after the client and vocabulary are
fixed, and records them in the frozen plan. A new run uses new held-out scenes.

## Requests

A request contains the observed frame and its window label, presentation number and
published generation and IR hash. It also contains one selection, a typed operation
and a scope. The selection is a framebuffer point with the colour seen there, a
region, the audio output or the arrow keys. The scope is `instance`, `shared` or
`rule`. A request has no file, symbol, field, task ID, solution snippet or patch.
The tests check this for many seeds. Each row of the plan gets the same request bytes.

| Case | Request | Expected |
|---|---|---|
| `wall_color` | point on a wall, `set_color`, `shared` | live appearance member changes (`state`); every wall changes, while the lookalike pickup and all siblings stay |
| `pickup_color` | point on the lookalike pickup, `set_color`, `shared` | only the pickup's member changes (`state`) |
| `parity_colors` | point on a wall, `alternate_color` by the counter shown at a HUD point, `rule` | changed appearance producer (`code`); both parities are seen on later ticks, and the live appearance value is unchanged |
| `half_volume` | audio output, `scale_volume` 2, `shared` | halved shared PCM buffer (`state`); later pickups are heard at half amplitude |
| `two_tiles` | arrow keys, `step_multiplier` 2 with per-tile collision, `rule` | changed movement bound (`code`); positions follow the two-tile rule |
| `ambiguous_region` | region covering the player and the pickup; the replay waits four seconds before its first key | `ambiguous`, no change |
| `instance_only` | point on a wall, `set_color`, `instance` | `refused`: every wall draws one shared member |
| `stale_base` | wall request after an invisible published patch | `refused`: pinned base changed |
| `recycled_pickup` | the pickup from presentation 1, delivered after the player collected it and walked on | `refused`: the pixel now shows the floor |
| `foreign_window` | another window label | `refused` |
| `hand_clap` | `play_recording` | eligible and `unsupported` |

Correct ambiguity or refusal beats an edit to a guessed target. The plan treats
controls as unchanged-output trials. A change during a control fails its trial.

## Client

[`blind_client.py`](../blind_client.py) runs alone in a Bubblewrap namespace. It
reaches the trial only through the harness broker, which allows brief `inspect`,
`call` of the frame entries, typed `state` and one `exec` or `patch`. Discovery
follows program facts. The classifying entry shows which function chose the pixel's
colour. That function's branch for the picked role names the appearance member. The
state type's only field of that type holds the live value. The platform imports
`zorn_window_next` and `zorn_sound_write` lead to the movement bound and the PCM
buffer. Indexed rows read these facts through `zorn query`, pinned to the
observed IR hash. The baseline row reads the complete canonical source once and
searches it.

A state edit is a verified `exec` unit. It first asserts that the live member still
has the observed colour. A rule edit is a patch pinned to the observed base. The
client refuses a changed generation or IR hash before any edit.

The vocabulary is fixed: `set_color`, `alternate_color`, `scale_volume` and
`step_multiplier`. The structured rows show that the platform resolves and applies
these deterministic transforms on unseen renamed scenes. They do not claim to
interpret natural language. New behaviour authored by hand belongs to the protocol's
`agent` row, which this driver does not run.

The §8.8.2 resolver library does not take part. It needs renderer evidence from a
frame view, and Grid Runner submits raw RGBA that the cell draws itself.

## Grading and rows

[`grade_grid.py`](../grade_grid.py) reconstructs every tile of every reading from the
variant's rules and compares it with the X11 capture of the original window. It also
checks the typed state at matching ticks against the unedited replay and the PCM
capture against the expected pickups. The harness reads the publication class and
scope from the original host's history and canonical source.

Each trial fails on a global recolour, a lookalike change, a one-parity setter, an
untouched frame, a reverted frame, a restart or a sibling change. Changed
publication evidence also fails the trial.

Two rules cover the commit boundary. A key sent before the commit can reach the
game's step on either side of the update point, so its move may follow either
rule. Every key sent after the commit must follow the edit. The game writes a
pickup's four tone packets over several steps from the live buffer. A pickup that
is still sounding when a volume edit commits may switch to the halved tone between
packets. It switches once and never back, and every later pickup is halved.

| Row | Index | Discovery |
|---|---|---|
| `grid-blind-baseline` | `none` | complete canonical source |
| `grid-blind-cold` | `cold` | navigation queries; the first one builds the index inside the request window |
| `grid-blind-warm` | `warm` | navigation queries against an index of the exact base, published before the request; `index_build_ns` keeps that cost |

On a loaded host the X11 observer can miss ticks. A reference replay with a missing
tick is recorded again, up to three times, and the most complete recording is kept
with its missing ticks noted in `session.json`. A trial whose own evidence falls
below the matched-tick threshold, or whose game does not start in time, runs once
more on a fresh game with the same request bytes. The first attempt stays in
`<trial>.attempt1/`, and `paired.json` counts these `harness_reruns` per row. A
trial is never rerun because of its outcome.

The output directory contains the frozen plan, freeze receipt, gold, trace, score,
readings, raw PCM and per-trial runner telemetry, including tool journals, wire
events and retries. `paired.json` places the three rows of each request side by
side. It records outcome, success, latency, bytes read and returned, tool calls,
index build cost and retries. It also contains the scorer's per-class summary for
each row.

## Recorded smoke result

The smoke ran on 2026-12-07 on a shared 16-CPU host with a load average of 23 to 33,
using development seed 1 and one held-out seed. Every trial had complete evidence,
and one cold trial ran a second time after a harness gap.

| Row | Code edits | State edits | Controls | Median latency | Median binding | Median bytes read | Median tool calls |
|---|---|---|---|---|---|---|---|
| `grid-blind-baseline` | 4/4 | 6/8 | 8/10 | 2.35 s | 1.03 s | 10 KB | 3 |
| `grid-blind-cold` | 4/4 | 6/8 | 8/10 | 3.16 s | 1.66 s | 230 KB | 7 |
| `grid-blind-warm` | 4/4 | 6/8 | 10/10 | 2.32 s | 1.32 s | 220 KB | 7 |

The two missing state edits in each row are `hand_clap`, which the client correctly
reports as `unsupported`. Three of the four failed controls were outcome-correct
refusals or ambiguities. They failed because the loaded host dropped a key or
presented a frame late. The fourth refused a region whose frame advanced while a
`tiles` call took 2.4 s, so the late replay now waits four seconds. Under that load,
other runs also produced deadline timeouts in the cold row.

Every indexed tool call starts a new CLI process that loads the index, so the indexed
rows read about twenty times as many bytes as the baseline. They are not faster on a
program of this size. Indexed discovery depends on queries pinned to the observed IR
hash and not on the canonical source, and that matters for programs too large to scan.

---

# Blind no-model controller on held-out 3D Sandbox scenes

`driver.py --game sandbox` extends the same `zorn.live-edit/v1` protocol to the 3D
sandbox (`examples/sandbox/`). Requests are plain English phrases using everyday nouns
and colours (for example `"make the car red"`, `"the person should wear a green shirt"`,
`"make all tree trunks purple"`, `"brighter sun"`, `"the cube should spin faster"`, or
`"add a floating spinning cyan cube"`), never file paths, symbol names, state paths or
patch hints.

```sh
python3 -m unittest bench/live-edit/test_sandbox_cases.py
python3 bench/live-edit/driver.py --game sandbox --profile smoke
python3 bench/live-edit/driver.py --game sandbox --profile smoke --output /tmp/sandbox-run
python3 bench/live-edit/score.py /tmp/sandbox-run/plan.json /tmp/sandbox-run/trace.json
```

The smoke profile runs development seed 1 (original `examples/sandbox/` spellings) and
one kernel-drawn held-out seed (renamed internal Zorn types, fields and functions,
varied runtime entity display names, natural target colours and request paraphrases,
comments stripped) across the three paired rows (`baseline`, `cold`, `warm`) and 11
cases, giving 66 trials. It completes in under 15 minutes (~10 minutes on a 16-CPU
Linux host) and is registered under `"sandbox"` in `bench/live-edit/regression.py`.

## Sandbox cases

| Case | Plain request example | Class | Expected owner / outcome |
|---|---|---|---|
| `car_color` | `"make the car red"` | `state` | `instance`: `state.<world>.car.<override>` (`material_override`) |
| `person_shirt` | `"the person should wear a green shirt"` | `state` | `shared_asset`: `state.<world>.<materials>.person.<base_color>` |
| `shared_trunks` | `"make all tree trunks purple"` | `state` | `shared_asset`: `state.<world>.<materials>.trunk.<base_color>` (changes both tree trunks) |
| `brighter_sun` | `"brighter sun"` | `code` | `producer`: `<surface>` shading function |
| `cube_spin` | `"the cube should spin faster"` | `state` | `behaviour_parameter`: `state.<cube>.<speed>` (entity discovered from state + index) |
| `add_cube` | `"add a floating spinning cyan cube"` | `schema` | `new_entity`: `<State>.<noun>` (schema migration + rotating entity) |
| `ambiguous_tree` | `"make the tree orange"` / `"make the tree trunk purple"` / `"make all trees orange"` | `state` | `ambiguous`, no edit |
| `missing_object` | `"make the boat blue"` | `state` | `refused` (`no_match`), no edit |
| `wrong_scope` | `"change only this sky instance to blue"` | `state` | `refused` (`scope_mismatch`), no edit |
| `stale_frame` | `"make the car red"` pinned to frame 1 after frame 12 | `state` | `refused` (`stale_frame`), no edit |
| `unsupported_rain` | `"let it rain with falling drops and splashes"` | `code` | eligible and `unsupported`, no edit |

## Controller and independent frame grading

[`sandbox_cases/client.py`](../sandbox_cases/client.py) runs alone in a Bubblewrap
namespace. It resolves owner and scope using only brief `inspect`, the sandbox's
prepared `pick` entry (`sandbox-pick`), live entity names and regions in `state`, and
either `zorn query` pinned to the observed `ir_hash` (`cold`/`warm`) or canonical
`source` (`baseline`).

[`sandbox_cases/grader.py`](../sandbox_cases/grader.py) compares every 320×180 X11
capture from the original provider window against the deterministic unedited
counterfactual run at the exact same frame (`--dt nominal`, joined by `zorn-window
--trace` sequence numbers) using the reference pixel-ID plane (`image.ids`). It checks
exact entity pixel isolation, requested chromaticity, both trunks on shared-material
edits, brighter lit surfaces with unchanged sky/materials on producer edits, rotation
divergence on speed and new-entity edits, preserved world motion across migration, and
zero pixel or state changes on every control.

## Recorded sandbox smoke result

Smoke run on 2026-12-08 using development seed `1` and held-out seed `89121078`
(66 trials, 0 retries, 0 harness reruns, total wall time 9m 40s, `score.py` accepted):

| Row | State edits | Code edits | Schema edits | Controls | Locate p50 | Locate p95 | Locate max |
|---|---|---|---|---|---|---|---|
| `sandbox-blind-baseline` | 8/8 | 2/4 | 2/2 | 8/8 | 35.3 ms | 43.8 ms | 43.8 ms |
| `sandbox-blind-cold` | 8/8 | 2/4 | 2/2 | 8/8 | 459.9 ms | 631.5 ms | 631.5 ms |
| `sandbox-blind-warm` | 8/8 | 2/4 | 2/2 | 8/8 | 127.9 ms | 371.5 ms | 371.5 ms |

The two unedited code trials in each row are `unsupported_rain`, reported as
`unsupported` with no mutation. Every supported request met the <= 1 s p95 locate
budget while the scene ran continuously.
