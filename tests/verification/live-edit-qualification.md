# Live-Edit One-Second Release Qualification (`tk-09ee38`)

**Decision: `no-go` (measured release gate miss on clean candidate revision `6173083024ba3af02d2da2b17843245011b1dd73`).**

The release targets (`<50 ms` p95 verified warm binding and `<1000 ms` verified, observable local code and instance edits on warm 100k and 1M checked-line playable workloads, plus all fixed deterministic standard cases correct and within budget) are **not lowered**. All hardware/provenance checks, the 3D sandbox showcase, all 5 mandatory negative controls, all 4 anti-gaming checks, and the small-corpus sanity tier (`1,041` lines) passed, and warm 100k local code edits improved **4.0×** over the cold baseline (`51.48 s -> 12.89 s`, reusing 23/25 native fragments with bit-identical cold/warm bundle hashes). However, warm 100k workloads still exceed the 50 ms binding and 1,000 ms edit targets, the 1M-line cold native build timed out at the frozen 300 s limit, and the deterministic standard-case gate passed 3/14 cases within budget (11/14 functionally correct).

- Qualification harness: [`bench/live-edit/qualify.py`](../../bench/live-edit/qualify.py)
- Frozen reference-machine profile: [`live-edit/reference-profile.json`](live-edit/reference-profile.json) (SHA-256: `538f22eb76d8f6082d1ba9d8e433a118706ab2932e5dd19627832f4637ed83a4`). The [current profile](../../bench/live-edit/reference-profile.json) pins Haiku for future agent runs.
- Complete machine-readable verdict: [`live-edit/qualification.json`](live-edit/qualification.json)
- Frozen plan & receipt: [`live-edit/plan.json`](live-edit/plan.json) · [`live-edit/freeze-receipt.json`](live-edit/freeze-receipt.json) (`plan_sha256`: `d5b527fa2f4e2973ffec7f8dfcc28efabb8b50e42c9fd6cbe96cb9d012e602e8`)
- Offline re-evaluation bundle: [`live-edit/raw-bundle.json`](live-edit/raw-bundle.json)

Re-evaluate the captured raw evidence deterministically without re-running hardware:

```sh
python3 -B bench/live-edit/qualify.py --evaluate tests/verification/live-edit --profile-file tests/verification/live-edit/reference-profile.json
python3 -B bench/live-edit/score.py tests/verification/live-edit/sandbox-blind/plan.json tests/verification/live-edit/sandbox-blind/trace.json
python3 -B bench/live-edit/score.py tests/verification/live-edit/haiku-agent/plan.json tests/verification/live-edit/haiku-agent/trace.json
python3 -B bench/live-edit/score.py tests/verification/live-edit/low-effort-agent/plan.json tests/verification/live-edit/low-effort-agent/trace.json
```

Re-run the full live qualification on a matching reference host:

```sh
python3 bench/live-edit/qualify.py --profile reference --agent-backend claude-code --agent-model claude-haiku-5-5
```

---

## 1. Frozen Conditions Before Measurement

Captured on `2026-12-08T11:29:37Z` (total duration `24m 28s`) on a clean linked Git checkout (`git_dirty: false`, `environment_stable: true`, `hardware_match: true`).

| Dimension | Frozen value |
|---|---|
| Candidate revision | `6173083024ba3af02d2da2b17843245011b1dd73` (clean working tree) |
| Clock domain | `CLOCK_MONOTONIC` (`e259376e-3cf3-4db0-b709-0a11daf9c2c8:time:[4026531834]`) |
| CPU / RAM / OS | Intel Core Ultra 7 255H (16 logical CPUs, affinity `0..15`), 32,489,512,960 B RAM, Linux `7.3.6-11-omarchy` x86_64, glibc 2.44 |
| Load average | Before: `0.85 / 0.86 / 1.58` · After: `1.36 / 2.22 / 2.03` |
| Toolchain | GCC `16.2.1 20260810`, Clang `23.1.5`, Rust/Cargo `1.100.1`, Python `3.14.10`, bubblewrap `0.13.1`, Docker `29.10.1`, SDL2 `2.32.74`, X11 `1.8.14`, XTest `1.2.6`, PulseAudio `17.0` |
| Built binary digests (SHA-256 prefix) | release `zorn` `d9d5fe65d8351398`, debug `zorn` `c18912ea94275b52`, `zorn-host` `528613ffa3ffa58b`, `zorn-window` `d5463e20dd719e9d`, `zorn-sound` `10a861c33eac83f1`, `sandbox-pick` `13332544ff0ed840` |
| Storage profile | `/var/tmp` on `btrfs` (`rw,noatime,compress=zstd:1,ssd,discard=async`, 772 GB available); private `0700` per-run `XDG_CACHE_HOME`; base-only `verified-bases`, bounded 256×2 MiB `native-fragments`, per-`ir_hash` `.zornnav`; prebuilt candidate patches prohibited |
| Input seeds | Large corpus: `20261207` (`initial_room: 0`); Sandbox standard cases: `1`; Low-effort Grid agent: `1` |
| State sizes (ABI `state_size`) | Corpus `small`: `296 B`, `100k`: `296 B`, `million`: unbuilt (`expected: 296 B`) |
| Sample counts | `small`: 10 warm binding, 3 paired `state`, 3 paired `code_local`, 1 paired `code_fanout`/`schema`; `100k`: 10 warm binding, 3 paired `state`, 3 paired `code_local`, 1 paired `code_fanout`/`schema`; `million`: 5 warm binding, 1 paired each (300 s command timeout) |
| Edit sequences (unique unseen candidates) | `state` stamina: `[11, 10, 9]`; `code_local` upper crystal glyph: `[43, 45, 61]` (`+`, `-`, `=`) |

---

## 2. Primary Qualification Gate: Warm 100k and 1M Playable Workloads (Paired Baseline vs Candidate)

Every `small` and `100k` edit pair alternated `baseline_cold` (`ZORN_CACHE=off`, unindexed full-source discovery) and `candidate_warm` (warm `.zornnav` + fresh per-sample copy of base-only `verified-bases` and `native-fragments` caches — never a candidate cache from an earlier sample) under identical hardware, seed, binaries, and storage. All `small` and `100k` trials had `0` restarts, `0` dropped inputs, `0` missed logical frames, `0` prebuilt patches, and **100% cold/warm `bundle_hash` and `ir_hash` parity**.

Raw reports: [`live-edit/corpus-small.json`](live-edit/corpus-small.json) · [`live-edit/corpus-100k.json`](live-edit/corpus-100k.json) · [`live-edit/corpus-million.json`](live-edit/corpus-million.json)

| Tier (checked lines) | Track | Class | Budget | Correct / Eligible | Meeting budget / Eligible | p50 (ms) | p95 (ms) | p99 (ms) | max (ms) | Gate |
|---|---|---|---:|---:|---:|---:|---:|---:|---:|---|
| `small` (1,041, sanity) | `baseline_cold` | `binding` | `<50 ms` p95 | 1/1 | 1/1 | 31.70 | 31.70 | 31.70 | 31.70 | — |
| `small` (1,041, sanity) | `candidate_warm` | `binding` | `<50 ms` p95 | 10/10 | **10/10** | 7.59 | **8.08** | 8.08 | 8.08 | PASS (non-qualifying) |
| `small` (1,041, sanity) | `baseline_cold` | `state` | `<1000 ms` | 3/3 | 3/3 | 119.29 | 169.14 | 169.14 | 169.14 | — |
| `small` (1,041, sanity) | `candidate_warm` | `state` | `<1000 ms` | 3/3 | **3/3** | 134.10 | **136.32** | 136.32 | 136.32 | PASS (non-qualifying) |
| `small` (1,041, sanity) | `baseline_cold` | `code_local` | `<1000 ms` | 3/3 | 3/3 | 870.17 | 872.92 | 872.92 | 872.92 | — |
| `small` (1,041, sanity) | `candidate_warm` | `code_local` | `<1000 ms` | 3/3 | **3/3** | 413.25 | **415.12** | 415.12 | 415.12 | PASS (non-qualifying) |
| **`100k` (110,200, qualifying)** | `baseline_cold` | `binding` | `<50 ms` p95 | 1/1 | 0/1 | 3,328.26 | 3,328.26 | 3,328.26 | 3,328.26 | — |
| **`100k` (110,200, qualifying)** | **`candidate_warm`** | **`binding`** | **`<50 ms` p95** | **10/10** | **0/10** | **616.24** | **666.62** | **666.62** | **666.62** | **MISS (`no-go`)** |
| **`100k` (110,200, qualifying)** | `baseline_cold` | `state` | `<1000 ms` | 3/3 | 0/3 | 7,556.97 | 7,595.26 | 7,595.26 | 7,595.26 | — |
| **`100k` (110,200, qualifying)** | **`candidate_warm`** | **`state`** | **`<1000 ms`** | **3/3** | **0/3** | **5,461.70** | **5,511.87** | **5,511.87** | **5,511.87** | **MISS (`no-go`)** |
| **`100k` (110,200, qualifying)** | `baseline_cold` | `code_local` | `<1000 ms` | 3/3 | 0/3 | 51,478.09 | 58,500.39 | 58,500.39 | 58,500.39 | — |
| **`100k` (110,200, qualifying)** | **`candidate_warm`** | **`code_local`** | **`<1000 ms`** | **3/3** | **0/3** | **12,892.31** | **12,939.34** | **12,939.34** | **12,939.34** | **MISS (`no-go`)** |
| **`million` (1,100,299, qualifying)** | `candidate_warm` | `binding` | `<50 ms` p95 | 0/5 | **0/5** | — | — | — | — | **MISS (`cold_build_timeout`)** |
| **`million` (1,100,299, qualifying)** | `candidate_warm` | `state` | `<1000 ms` | 0/1 | **0/1** | — | — | — | — | **MISS (`cold_build_timeout`)** |
| **`million` (1,100,299, qualifying)** | `candidate_warm` | `code_local` | `<1000 ms` | 0/1 | **0/1** | — | — | — | — | **MISS (`cold_build_timeout`)** |

**Paired warm-over-cold speedup (same hardware, seed, binaries, and edits):**
- `small`: `code_local` p50 `0.4749×` (14/16 native fragment hits vs 0/16 cold); `state` p50 `1.1241×` (on 30 KB source, two CLI `query` launches exceed one `source` read).
- `100k`: `code_local` p50 **`0.2504×`** (23/25 native fragment hits, 2 misses vs 0/25 cold); `state` p50 **`0.7227×`**.
- `100k` warm base priming (recorded outside edit interval, never prebuilt candidates): `navigation_index_build_ns = 3,427.2 ms`, `verified_base_seed_ns = 7,788.8 ms`, `native_fragments_seed_count = 24` (`8.47 MB`).

### Stage Attribution for Primary Misses (`100k` and `million`)

All values are p50 across the measured samples on `candidate_warm` (with `baseline_cold` shown for comparison):

| Miss | Total p50 / p95 | Stage breakdown (p50) | Dominant bottleneck |
|---|---|---|---|
| `100k.binding` (`<50 ms` p95) | 616.2 / 666.6 ms | One `zorn query` CLI invocation reads and checksum-validates the 14.0 MB `.zornnav` + 3.5 MB `.zorn` files from disk on every process start (`index_outcome: "loaded"`). | `cli_index_load_and_verify` (13.3× budget) |
| `100k.state` (`<1000 ms`) | 5,461.7 / 5,511.9 ms (cold: 7,557.0 ms) | `binding = 1,284.6 ms` (23.5%, 2 `zorn query` CLI calls) · `exec_cli = 4,175.8 ms` (76.5%: reading/decoding 33 MB `verified-bases` pack + compiling REPL unit) · `submit_to_reply = 1.1 ms` · `observation = 0.9 ms` · `other = 0.4 ms`. | `exec_cli_ns` (4.2× budget alone; `binding` also 1.3× budget) |
| `100k.code_local` (`<1000 ms`) | 12,892.3 / 12,939.3 ms (cold: 51,478.1 ms) | `c_compilation = 3,991.4 ms` (31.0%: `compile = 3,333 ms` for 2/25 fragments + `qualify = 481 ms` + `link = 95 ms`) · `binding = 3,847.6 ms` (29.8%, 6 sequential `zorn query` CLI calls) · `other = 3,343.2 ms` (25.9%: 33 MB `verified-bases` pack decode/rebuild/re-encode) · `c_generation = 1,076.5 ms` (8.4%: whole-program C projection) · `verification = 558.2 ms` (4.3%, down from 1,855 ms cold) · `submit_to_reply = 15.7 ms` · `patch_ready = 0.8 ms` · `observation = 0.7 ms` · `snapshot_clone = 0.008 ms` · `publication = 0.003 ms`. | Four compiler/CLI stages each individually exceed 1,000 ms (`c_compilation`, `binding`, `other`/pack I/O, `c_generation`); host swap+observation is `<17 ms`. |
| `million.cold_build` (blocks all live trials) | `build` timed out at `300.49 s` | `generate = 4.07 s` (32.35 MB source, 118,006 functions) · `check = 11.30 s` (`ok`, 0 errors) · `build > 300.0 s` (`limited`, timeout; sampled peak RSS `15.85 GB`, disk `149.9 MB`). | `cold_build_timeout` before any live session can start |

---

## 3. Fixed Deterministic Standard-Case Gate

Requires **every** fixed deterministic standard case to be both functionally correct AND within budget (`<50 ms` binding, `<1000 ms` observable edit). **Result: `FAIL` (`3/14` within budget, `11/14` correct).**

| Standard case | Workload / Seed | Class | Correct | Binding (ms) | Effect (ms) | Within budget |
|---|---|---|---:|---:|---:|---:|
| `std.corpus.small.binding` | corpus-small / `20261207` | `binding` | Yes | 8.08 (p95) | — | **Yes** |
| `std.corpus.small.state` | corpus-small / `20261207` | `state` | Yes | 18.13 (p50) | 136.32 (max) | **Yes** |
| `std.corpus.small.code_local` | corpus-small / `20261207` | `code_local` | Yes | 46.84 (p50) | 415.12 (max) | **Yes** |
| `std.corpus.100k.binding` | corpus-100k / `20261207` | `binding` | Yes | 666.62 (p95) | — | No |
| `std.corpus.100k.state` | corpus-100k / `20261207` | `state` | Yes | 1,284.61 (p50) | 5,511.87 (max) | No |
| `std.corpus.100k.code_local` | corpus-100k / `20261207` | `code_local` | Yes | 3,847.60 (p50) | 12,939.34 (max) | No |
| `std.corpus.million.binding` | corpus-million / `20261207` | `binding` | No | — | — | No |
| `std.corpus.million.state` | corpus-million / `20261207` | `state` | No | — | — | No |
| `std.corpus.million.code_local` | corpus-million / `20261207` | `code_local` | No | — | — | No |
| `std.sandbox.car_color` | sandbox warm / `1` | `state` | Yes | 147.17 | 700.19 | No (binding >=50 ms) |
| `std.sandbox.person_shirt` | sandbox warm / `1` | `state` | Yes | 86.46 | 702.74 | No (binding >=50 ms) |
| `std.sandbox.shared_trunks` | sandbox warm / `1` | `state` | Yes | 88.30 | 699.67 | No (binding >=50 ms) |
| `std.sandbox.brighter_sun` | sandbox warm / `1` | `code` | Yes | 94.35 | 1,802.27 | No (binding & effect) |
| `std.sandbox.cube_spin` | sandbox warm / `1` | `state` | Yes | 289.92 | 903.42 | No (binding >=50 ms) |

*(Note: `driver.py --game sandbox` invokes the debug `zorn` CLI and spawns multiple CLI `zorn query` calls per request on the `warm` row; on its paired `baseline` row, single-source discovery bound all 5 cases in `25.9–35.3 ms` and applied all 4 state edits in `600–603 ms`.)*

---

## 4. 3D Sandbox Showcase (`examples/sandbox/`)

**Result: `PASS` (`showcase_ok: true`, `blind_driver_ok: true`).**

### Live Scripted Showcase (release CLI, private Xvfb, real `zorn-window`, X11 pixel oracle)

Raw report: [`live-edit/sandbox-showcase.json`](live-edit/sandbox-showcase.json). All 9 edits succeeded on the original PID and X11 window (`60 Hz`, max frame gap `16.14–18.53 ms`), car motion continued uninterrupted across every edit, and `09-broken.patch.zorn` triggered `E_PROBATION_TRAP` and rolled back cleanly.

| Edit | Class | CLI elapsed (ms) | Verify + build (ms) | Submit to reply (ms) | Observed effect (ms) | Max frame gap (ms) |
|---|---|---:|---:|---:|---:|---:|
| `01-car.exec.zorn` | instance state | 186.4 | 179.9 | 0.90 | **219.0** | 16.24 |
| `02-shirt.exec.zorn` | shared material | 194.1 | 184.5 | 4.43 | **231.9** | 16.14 |
| `03-sun.patch.zorn` | local producer code | 452.8 | 440.6 | 4.17 | **487.4** | 16.24 |
| `04-cube.patch.zorn` | schema migration | 1,200.0 | 1,190.0 | 2.87 | 1,235.1 | 16.52 |
| `05-rain.patch.zorn` | schema migration | 1,230.8 | 1,211.3 | 3.18 | 1,288.3 | 16.56 |
| `06-moon.patch.zorn` | schema migration | 840.9 | 823.0 | 10.13 | 4,974.5 *(waits for orbit)* | 16.46 |
| `07-camera.patch.zorn` | schema migration | 1,225.9 | 1,216.8 | 3.01 | 1,231.7 | 18.53 |
| `08-shading.patch.zorn` | local shader code | 681.2 | 671.3 | 2.53 | **701.3** | 16.62 |
| `09-broken.patch.zorn` | probation rollback | 696.7 | 678.9 | 6.66 | **737.6** (`rollback: true`) | 16.41 |

### Blind No-Model Sandbox Standard Run (`driver.py --game sandbox`, seed 1)

Raw reports: [`live-edit/sandbox-blind/plan.json`](live-edit/sandbox-blind/plan.json) · [`live-edit/sandbox-blind/trace.json`](live-edit/sandbox-blind/trace.json) · [`live-edit/sandbox-blind/score.json`](live-edit/sandbox-blind/score.json) · [`live-edit/sandbox-blind/paired.json`](live-edit/sandbox-blind/paired.json)

All 33 trials across `baseline`, `cold`, and `warm` were accepted by `score.py` (`accepted: true`, `expected: true`, `0` retries, `0` harness reruns, `4/4` controls passed in every row, `unsupported_rain` reported as eligible `unsupported` without mutation):
- `sandbox-blind-baseline`: locate p50 `28.7 ms` / p95 `35.3 ms` / max `35.3 ms`; state `4/4 <1000 ms` (600–603 ms), code `0/2 <1000 ms` (`brighter_sun` 2,001 ms; `unsupported_rain` unsupported), schema `add_cube` 2,202 ms.
- `sandbox-blind-cold`: locate p50 `400.1 ms` / p95 `599.1 ms` / max `599.1 ms`; state `1/4 <1000 ms` (899–1,206 ms), code `0/2 <1000 ms` (`brighter_sun` 2,202 ms), schema `add_cube` 2,800 ms.
- `sandbox-blind-warm`: locate p50 `147.2 ms` / p95 `340.7 ms` / max `340.7 ms`; state `4/4 <1000 ms` (700–903 ms), code `0/2 <1000 ms` (`brighter_sun` 1,802 ms), schema `add_cube` 2,602 ms.

---

## 5. Mandatory Negative Controls and Anti-Gaming Gate Checks

**Result: `PASS` (`100%` of all 5 negative controls and all 4 anti-gaming checks passed).** Raw report: [`live-edit/negative-controls.json`](live-edit/negative-controls.json)

| Control | Live verification | Scorer / gate verification | Status |
|---|---|---|---|
| `wrong_scope` | Sandbox `"change only this sky instance to blue"` refused with `scope_mismatch`, zero pixel/state change. | Mutated `binding.scope` on fixture with matching pixels rejected by `score.py` (`wrong_scope`). | **PASS** |
| `stale_target` | `small` and `100k` stale patches refused (`E_PATCH_STALE_BASE`, state unchanged); stale nav queries refused (`E_NAVIGATION_STALE_BASE`); sandbox `stale_frame` refused (`stale_frame`). | Stale control mutation rejected by `score.py` (`failed_control_change`). | **PASS** |
| `lost_inputs` | `scale_local.pacing_counts` detected `missed_frames: 2, dropped_inputs: 2` on injected stall/cursor lag; live `small`/`100k` trials enforced `dropped_inputs == 0`. | Gate rejects any sample with `dropped_inputs > 0` (`no-go`). | **PASS** |
| `missing_outputs` | Sandbox `missing_object` (`"make the boat blue"`) refused with zero pixel/state change. | `missing-samples.json` raises `InvalidReport`; missing effect reading rejected (`effect_missing`). | **PASS** |
| `restarting` | Live host stop + restart on same `small` bundle changed PID (`4005986 -> 4005994`) and rejected old-base query (`E_NAVIGATION_STALE_BASE`). | `restarts: 1` / changed `session_end` rejected by `score.py` (`restart`) even with matching output. | **PASS** |
| `anti_gaming` | Verified programmatically in `qualify.py` and `test_qualify.py`. | Gate rejects `index_only`, `missing_hardware`, `prebuilt_patch` (`misses == 0` or duplicate `ir_hash`), and `track_substitution`. | **PASS** |

---

## 6. Separate Non-Substitutable Tracks

None of the following tracks can substitute for the warm 100k/1M primary gate (`substitutable_for_primary_gate: false`).

### 6.1 Low-Effort End-to-End Including Model Delays (`agent_run.py --profile low-effort`)

**Required agent result: failed.** A separate run used Claude Code `2.1.337`, `claude-haiku-5-5`, low effort, a fresh session per trial, only the authorized MCP tools, a warm index and `model_seed: null`. It froze seed `1`, three cases and a 6,000 ms deadline before the trials. The runner was based on commit `55df758` with uncommitted harness changes; its exact SHA-256 (`8b73dc361e081fbb3f93c8452eb430ab109ba3063c63ee0467606bb1e74292c5`) and executable digests are in the frozen plan.

All three trials timed out. Neither eligible edit had a verified binding or observed effect (`0/2` within 1,000 ms), and the ambiguous-region control did not return the required ambiguity (`0/1`). Each trial retained the original session with no dropped inputs, restarts or stalls. The recorded agent interval was 5,993–5,995 ms; wait and reasoning could not be separated. This failure is filed as [`tk-5ba7c2`](../../.tickets/tk-5ba7c2.md).

Raw Haiku evidence: [`plan.json`](live-edit/haiku-agent/plan.json) · [`freeze.json`](live-edit/haiku-agent/freeze.json) · [`trace.json`](live-edit/haiku-agent/trace.json) · [`score.json`](live-edit/haiku-agent/score.json) · [`paired.json`](live-edit/haiku-agent/paired.json). The directory also retains each trial's runner, independent readings and replay captures.

The original `qualification.json` and raw bundle retain the earlier Qwen run unchanged; that is an **additional local row**, not the required Haiku result. Its Ollama backend used `qwen3.5:4b`, low effort, `thinking: false`, `temperature: 0`, seed `1` and the same three case names and timeout.

Raw reports: [`live-edit/low-effort-agent/plan.json`](live-edit/low-effort-agent/plan.json) · [`live-edit/low-effort-agent/trace.json`](live-edit/low-effort-agent/trace.json) · [`live-edit/low-effort-agent/score.json`](live-edit/low-effort-agent/score.json) · [`live-edit/low-effort-agent/paired.json`](live-edit/low-effort-agent/paired.json)

| Row | Mode | Index | Eligible `<1000 ms` | Controls passed | Outcomes | Median `agent_elapsed` |
|---|---|---|---:|---:|---|---:|
| `grid-agent-floor` | `structured` | `none` | 0/2 | 1/1 | `ambiguous: 1`, `unsupported: 1` (`vertical_dash`), `error: 1` (`wall_color`, pre-existing `driver.py` proxy missing A102 `eval_prepare`, filed as `tk-edae0f`) | 0 ms |
| `grid-agent-skill` | `agent` | `none` | 0/2 | **0/1** | 3/3 `timeout` at 6,000 ms deadline (`score.py` rejected on failed control) | 6,000 ms |
| `grid-agent-warm` | `agent` | `warm` | 0/2 | **0/1** | 3/3 `timeout` at 6,000 ms deadline (`score.py` rejected on failed control) | 6,000 ms |

*(Measured failure — `accepted: false`. Never substituted with the deterministic floor.)*

### 6.2 Migrations and High-Fanout Changes

Raw reports: [`live-edit/corpus-small.json`](live-edit/corpus-small.json) · [`live-edit/corpus-100k.json`](live-edit/corpus-100k.json) · [`live-edit/corpus-million.json`](live-edit/corpus-million.json) · [`live-edit/sandbox-showcase.json`](live-edit/sandbox-showcase.json) · [`live-edit/sandbox-blind/paired.json`](live-edit/sandbox-blind/paired.json)

| Tier | Change | Direct callers | Cold baseline (ms) | Warm candidate (ms) | Warm phase breakdown (ms) |
|---|---|---:|---:|---:|---|
| `small` (1,041) | `code_fanout` (`materials::crystal`) | 31 | 915.9 | 388.9 | bind 23.1, verify 3.8, cgen 8.6, ccomp 297.8 (14 hits / 2 misses) |
| `small` (1,041) | `schema` (`Game.bench_marker`) | — | 469.7 | 490.6 | bind 24.6, verify 8.6, cgen 7.5, ccomp 388.9 (single-TU) |
| `100k` (110,200) | `code_fanout` (`materials::crystal`) | **3,847** | 55,513.4 | **10,438.6** | bind 1,978, verify 598, cgen 1,055, ccomp 3,705 (23 hits / 2 misses — body-only edit keeps signature) |
| `100k` (110,200) | `schema` (`Game.bench_marker`) | — | 46,615.6 | 46,342.7 | bind 1,920, verify 1,038, cgen 1,003, ccomp 39,987 (single-TU migration path) |
| `million` (1,100,299) | `code_fanout` / `schema` | — | not run | not run | Blocked by 300 s cold native build timeout |
| `sandbox` (seed 1) | showcase `04-cube` / `05-rain` / `06-moon` / `07-camera`; blind `add_cube` | — | — | 1,232–1,288 ms (moon 4,975 ms); blind `add_cube` 2,602 ms | — |

### 6.3 Cold Builds

| Tier | Checked lines | Generate | Cold `check` | Cold `build` | Cold `navigation` | Bundle size | Sampled peak RSS |
|---|---:|---:|---:|---:|---:|---:|---:|
| `small` | 1,041 | 3.4 ms | 16.1 ms | 967.3 ms (16/16 misses) | 32.9 ms | 1.15 MB | 137.0 MB |
| `100k` | 110,200 | 323.0 ms | 1,117.1 ms | 47,698.0 ms (25/25 misses) | 3,427.2 ms | 108.6 MB | 3.14 GB |
| `million` | 1,100,299 | 4,067.7 ms | 11,296.5 ms (`ok`) | **>300,000 ms (`limited`, timeout)** | not run | — | 15.85 GB |

### 6.4 Native Game Performance (`bench/sandbox/compare.py --profile matched`)

Captured fresh on revision `6173083024ba` inside the pinned Docker container on CPU 5 (`bench/docker/run.sh --cpu 5 -- python3 bench/sandbox/compare.py --profile matched`). **100% of `source_sha256` entries match the candidate checkout, and all 8 compiler×resolution pairs matched all 64 camera-path RGBA FNV-1a checksums bit-for-bit.**

Raw report: [`live-edit/native-matched-report.json`](live-edit/native-matched-report.json)

| Resolution | Compiler | Zorn paced p50 (ms) | C paced p50 (ms) | Zorn / C p50 | Zorn uncapped FPS | C uncapped FPS | Zorn RSS (KiB) | C RSS (KiB) |
|---|---|---:|---:|---:|---:|---:|---:|---:|
| 320×180 | gcc | 0.82 | 0.79 | 1.04× | 1,255.25 | 1,541.00 | 5,760 | 2,756 |
| 320×180 | clang | 0.75 | 0.56 | 1.32× | 1,382.96 | 2,024.86 | 4,796 | 2,676 |
| 640×360 | gcc | 1.58 | 1.52 | 1.05× | 629.39 | 713.50 | 9,848 | 4,392 |
| 640×360 | clang | 1.60 | 1.42 | 1.13× | 609.43 | 770.12 | 8,552 | 4,304 |
| 1280×720 | gcc | 4.45 | 4.57 | **0.97×** | 216.24 | 233.80 | 25,764 | 10,300 |
| 1280×720 | clang | 4.98 | 4.63 | 1.08× | 192.44 | 225.54 | 25,044 | 10,336 |
| 1920×1080 | gcc | 10.22 | 10.11 | 1.01× | 91.87 | 97.91 | 53,048 | 19,336 |
| 1920×1080 | clang | 12.34 | 11.19 | 1.10× | 78.84 | 91.83 | 52,116 | 19,360 |

---

## 7. Reproducible Failing Cases

Reproduction commands follow; elapsed times depend on the machine and load:

1. **`corpus-100k-warm-binding`** (`seed=20261207`, `110,200` lines): warm `zorn query` p95 `666.62 ms` vs `<50 ms` budget (`cli_index_load_and_verify`). Raw: [`live-edit/corpus-100k.json`](live-edit/corpus-100k.json). Reproduce: `python3 bench/live-edit/qualify.py --profile reference`.
2. **`corpus-100k-warm-state`** (`seed=20261207`, `110,200` lines): `0/3 <1000 ms`, p95 `5,511.87 ms` (`exec_cli_ns=4,175.8 ms`, `binding_ns=1,284.6 ms`). Raw: [`live-edit/corpus-100k.json`](live-edit/corpus-100k.json). Reproduce: `python3 bench/live-edit/qualify.py --profile reference`.
3. **`corpus-100k-warm-code_local`** (`seed=20261207`, `110,200` lines): `0/3 <1000 ms`, p95 `12,939.34 ms` (`c_compilation_ns=3,991.4 ms`, `binding_ns=3,847.6 ms`, `other_ns=3,343.2 ms`, `c_generation_ns=1,076.5 ms`, `verification_ns=558.2 ms`). Raw: [`live-edit/corpus-100k.json`](live-edit/corpus-100k.json). Reproduce: `python3 bench/live-edit/qualify.py --profile reference`.
4. **`corpus-million-build`** (`seed=20261207`, `1,100,299` lines): `check` succeeded in `11.30 s`, cold native `build` timed out after `300.49 s` (`cold_build_timeout`, peak RSS `15.85 GB`), blocking all live 1M trials. Raw: [`live-edit/corpus-million.json`](live-edit/corpus-million.json). Reproduce: `python3 bench/live-edit/corpus.py --tier million --seed 20261207 --timeout 300 --verify`.
5. **`std.sandbox.{car_color,person_shirt,shared_trunks,brighter_sun,cube_spin}`** (`seed=1`): functionally `5/5` correct, `4/4` state effects `<1000 ms` (`700–903 ms`), but multi-process debug-CLI warm `zorn query` binding took `86.5–289.9 ms` (`>=50 ms`) and `brighter_sun` code edit took `1,802.3 ms` (`>=1000 ms`). Raw: [`live-edit/sandbox-blind/paired.json`](live-edit/sandbox-blind/paired.json). Reproduce: `python3 bench/live-edit/driver.py --game sandbox --profile smoke --seeds 1 --held-out 0`.
