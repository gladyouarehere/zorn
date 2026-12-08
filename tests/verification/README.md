# Release verification

The [live-edit one-second qualification](live-edit-qualification.md) records a measured no-go on the pinned large-game workloads and the separate low-effort agent track.

## GCC and Clang differential verification

Run `make test-diff-cc` from the repository root. It requires GCC, Clang, `cc`,
Python 3, GNU `timeout`, binutils, Cargo and Make; both C compilers must support
ASan and UBSan. Missing compilers, unsupported sanitizer or stack profiles,
build failures, timeouts, sanitizer reports and behavioral differences all fail
the target. This is a separate verification target, not a release qualification.
It builds the debug CLI and four isolated runtime hosts under
`runtime/build/diff-cc/`. `DIFF_CC_JOBS` controls the number of corpus workers
and host build jobs (default 4). Allow several minutes, especially for a cold
build or on a busy machine. `CARGO_TARGET_DIR` selects the Cargo build output.

The runner discovers every `.zorn` file in `tests/conformance/run/`. For each
fixture it compares GCC and Clang at `-O2`, then compares instrumented builds at
`-O1` with ASan and UBSan. Each result includes stdout, stderr, the complete
unpaginated reflected state, status, tick count and the entire trap record,
including code, function, line, column and expression. It also checks each
fixture's annotated expectations; agreement alone is not a pass. The sanitized
cells use a test-only unqualified build and mini host. A linker script hides
Clang's ASan metadata exports without disabling sanitizer instrumentation.
Both compilers also build both generations of five patch workloads at `-O2`,
with and without ASan/UBSan: a code-only edit, a schema change, probation
rollback, a trapping migration and a trapping byte-buffer migration. The
in-process host compares the reflected state and complete patch reply, including
fault sites, and checks that migration leaves the old allocation unchanged.

The real host exercises text and binary run-once output and output before a trap,
then the live counter's code patch, probation rollback, successful migration and rejected
migration. It compares the complete reflected states and fault records for GCC
and Clang. Each C compiler builds both an optimized host and an ASan/UBSan host;
the cells loaded by these hosts use the normal qualified, unsanitized build
profile. The separate mini-host runs instrument the generated cells themselves.

A real deadline can arrive at different safepoints and retain different
partial writes (§7.4–7.5). For fixtures expecting `TRAP_DEADLINE`, the
differential mini host delivers the same deadline at the eighth safepoint in
each build, so state and trap location can be compared exactly. The regular
conformance tests still exercise the actual wall-clock watchdog. Fixtures with
a deadline but no expected timeout use their ordinary deadline.

On failure, the target names the fixture, compiler and build mode and prints the
build error or both observations. E2E failures include the command and captured
output. Set `ZORN_KEEP_TEST_DIRS=1` to retain the mini-host bundles under
`compiler/target/tmp/zorn-codegen-tests/` for inspection. Host builds remain in
their ignored build directories; with `CARGO_TARGET_DIR` the retained bundles
are under its `tmp/zorn-codegen-tests/` instead. Temporary live-host directories
are removed.

## Product version 1.0.0

**Decision: the product version is 1.0.0.** The workspace version in `compiler/Cargo.toml` and the compiler crate entries of `compiler/Cargo.lock` and `bench/latency/Cargo.lock` move from 0.6.0 to 1.0.0 ([tk-6094ee](../../.tickets/tk-6094ee.md)). This numbers the qualified Linux 1.0 line; it is not another release qualification. Runtime ABI remains 1 (`ZORN_RT_ABI_VERSION`), managed wire remains 2, and the checkpoint, cell-journal and control-ledger formats are unchanged. No file under `runtime/` changed. No language feature, CLI option, diagnostic or wire method was added.

**Release-readiness policy.** A qualification attaches to a tested revision, and a version number is published only for code that passed its gates. For v0.2.0 to v0.6.0 the number was set on the candidate before testing, so the qualified binaries carried the version that shipped. The [Linux 1.0 candidate](#linux-language-10-release--qualified) and the [post-release audit](#linux-language-10-post-release-audit) were qualified with 0.6.0, and the release ticket left the number to a separate decision. The 1.0.0 revision therefore reran the whole Linux 1.0 gate before integration: `make test-compiler`, then `sh tests/e2e/linux-language/release.sh` on a clean checkout of exactly this change, with all 16 gates passing, `make test` and `make asan` among them.

**What the number changes.** Bundle manifests, including the copy embedded in the cell binary, record `compiler_version` 1.0.0, and the header comment of `generated.c` names `zorn-codegen-c 1.0.0`. `bundle_hash` is the SHA-256 of `generated.c` ([§6](../../DESIGN.md#6-the-living-artifact-format-code--live-schema-idl)), so a 1.0.0 build of a program has a different `bundle_hash`, binary file name and store artifact ID than a 0.6.0 build. Its `ir_hash`, type and body hashes, layouts and checkpoint encoding stay the same. A package recorded by 0.6.0 still rebuilds: with a different recorded compiler version, the rebuild checks the program's `ir_hash` but not the rebuilt `bundle_hash` ([§10.6.9](../../DESIGN.md#1069-versioned-packages-a70)). The CLI has no `--version` option, because [§8.3](../../DESIGN.md#83-unified-cli-zorn) defines none; the manifest field identifies the compiler that built a bundle. Earlier records and the benchmark reference runs keep the version they were measured with.

## Linux language 1.0 post-release audit

**Qualified on 6 December 2026.** Commit `41e410eb579563619a8123fb6b8aab23f61e13f6` passed all 16 Linux 1.0 gates in one run from 09:56 to 10:19 UTC on the Intel Core Ultra 7 255H workstation. Both `make test` and `make asan` reported nine end-to-end suites passed, zero failed and zero skipped. All seven application budgets passed. The linked checkout had a clean Git status before and after the gates and reused its build cache. Installation and application exercises used a fresh prefix.

The audit started from `584f1b3`, following the original application qualification on `85f8c8d`. The two correction commits are `b5535c9` and `41e410e`. The grammar now permits a qualified cell state declaration as required by §10.6.6. The JSON representation table includes the existing §10.6.8 sequence representation.

| Area | Verification |
|---|---|
| Libraries and live code | A patch migrates between two public module state types and calls a single-argument module function. The running host also checks module visibility for evaluation, execution and migration. The checker verifies that a library cannot call a root extern or cell method. |
| Arena iteration | A loop swaps two sequences of arenas while iterating and evaluates the index expression exactly once. Stable arena places retain their previous generated loop. |
| Deadline polling | A runtime test copies an 8,193-byte argument and observes polls before bytes 0, 4,096 and 8,192. Generated destruction and migration loops over arrays of owned elements also poll. |
| Reflective layout | Runtime tests check payload offsets, size, alignment and ownership against variant descriptors, and validate byte and string headers. |
| Release tooling | The Xvfb helpers take a consistent snapshot while SDL creates and destroys root children. Ten consecutive window lifecycle runs, the render test and the game test passed. Independent runs using the same evidence directory take an exclusive lock and preserve other files. |

The first audit candidate passed 14 of 16 gates. A disappearing SDL window caused Xlib to terminate the observation helper during `make test`, which also failed its summary gate. The sanitizer suite passed on that candidate. The earlier attempts for the original 1.0 candidate are recorded below.

The C runtime passed its strict GCC and Clang suites. The production and ASan/UBSan hosts each passed all 302 checks in the separate two-UID managed qualification. The work-queue project produced identical IR, state type, generated C and bundle hashes with the release base and the corrected compiler.

The checker now indexes main-block callees, traverses payload enum layout edges once per pass and skips the module reference walk for ordinary programs without modules. On pinned CPU 5, median end-to-end checking time for 2,500 functions and calls fell from 116.67 to 58.56 ms. For 4,096 alternating unit and payload variants it fell from 25.06 to 19.27 ms. Each pair produced identical IR hashes. [Compiler samples](../../bench/check-scaling-reference.json) · [Cross-language kernel measurements](../../bench/cross-language/README.md)

Two historical controls could not complete on this workstation. The v0.3.0 writer in `make test-array-extents` refused to start because its native stack profile does not cover the installed libc. The v0.6 QEMU smoke fixture requires glibc `2.44+r50+g1848099f063e-1`, while the workstation ran `2.44+r78+gfcfb867c58ab-1`. Their original qualification records remain below.

## Linux language 1.0 release — qualified

**Decision: the Linux language 1.0 applications of [`DESIGN.md` §10.6](../../DESIGN.md#106-linux-language-10-acceptance) (A60) are release-qualified on candidate `85f8c8dd716bd818b7371acb8e8f1476c447dd6e`, on the one recorded x86-64 Linux/glibc workstation below.** The qualifying run is the third complete run of `sh tests/e2e/linux-language/release.sh` on that candidate; all 16 gates passed. The two earlier runs on the same candidate each failed one gate, the application budgets, for the different reasons listed under [Attempts](#attempts-on-85f8c8d). Every other gate passed in all three runs. The candidate is `origin/main` at `dc578d9` plus the two tk-64cf92 commits that add `release.sh` and the [rejected-edit case](../e2e/linux-language/rejected-edit.sh). It was recorded on the [release ticket](../../.tickets/tk-64cf92.md) before the first run. The later commit that adds this record changes only documentation. Product version remained 0.6.0 (`compiler/Cargo.toml`) on this candidate; this record qualifies a revision, not a version number. Runtime ABI remains 1. The number changed later: see [Product version 1.0.0](#product-version-100).

**Prerequisites.** All predecessors of tk-64cf92 are `done` and integrated in the candidate: guide (tk-44a000), tuned budgets (tk-01c8e4), interactive recovery (tk-037869), derived command registration (tk-df4f0f), child processes (tk-469599), native provider packaging (tk-ffbe81), generic algorithms (tk-238334) and owned callables (tk-4efdc1). The candidate also contains the fixes found while preparing the release: provider build outputs are ignored (tk-7d6a15), and `guide.sh` finds the checkout root under the E2E runner (tk-5f176c), which had made `make test` fail on every host with Xvfb.

**What the gates exercise.** The application gates use the toolchain installed by the documented `make install` into a fresh prefix, not the build tree.

| Gate on `85f8c8d` (run 3) | Observed result |
|---|---|
| `preflight` | x86-64 Linux, glibc 2.44, unprivileged UID; Rust, C compiler, make, Python, binutils, pkg-config, Xvfb, SDL2, X11, XTest and PulseAudio development files present; bubblewrap available. |
| `clean_before`, `clean_after` | `git status --porcelain --untracked-files=all` empty before the first and after the last gate. Every run started with `make clean` and no `build/` or provider build directory. |
| `install` | `make install PREFIX=<fresh prefix>`: CLI `dc7532f267d8…`, production host `20bbb02db9ce…` (SHA-256), the host byte-identical to the one in the [historical benchmark reference](../../bench/linux-application-original-reference.json). |
| `first_program` | A file containing only `println("Hello, world!");` in a fresh directory, with a fresh `HOME`, `PATH` limited to the prefix and system directories, no Zorn variables and the checkout hidden by bubblewrap: exactly `Hello, world!\n`, exit 0. With `--json`: exactly one envelope on stdout, `exit_status` 0, `host` the installed host, the program line on stderr. |
| `guide` | `guide.sh` sources the [README walkthrough](../../README.md#install) blocks with a fresh home and prefix: install, `E_UNKNOWN_NAME` at `hello.zorn:1:1` and its correction, the packaged word counter outside the checkout (stdin, file, missing file exit 1), an HTTP request to the detached server, then the game on a private Xvfb display: three key presses reach the target, the speed patch applies with player, score, window and sound handles unchanged, and the next press moves two squares; the captured scoring PCM matches. |
| `package` | `package.sh` with the installed CLI: two applications packaged against one versioned library, a major-version mismatch refused (`E_LIBRARY_VERSION`), the source fixture deleted, then both packages rebuilt offline with identical IR and bundle hashes and run from a separate clean prefix with the checkout hidden; a damaged package input is `E_PACKAGE`. |
| `game` | `game.sh` with the installed toolchain: recorded keyboard input, pixel oracle, collision, score and PCM; live movement edit, state migration and a rejected patch in the same window. |
| `server` | `server.sh` with the installed toolchain: under continuous loopback traffic and with one client holding a partial request, the handler patch (no migration) and then the counter migration apply. PID, start time, listener and the held stream are unchanged; the migration trap of `bad-migration.zorn` is refused with the prior generation answering. Run 3: 33 requests, migration at request 21. The held client then received the new response. |
| `rejected_edit` | `rejected-edit.sh` with the installed toolchain: under the same traffic and held client, a handler that returns `42` for `Bytes` is refused with exit 1 and `E_TYPE_MISMATCH` located at `ill-typed.zorn:3`. Generation, IR hash, PID, listener and held stream stay unchanged and every response is still `ok`. The corrected handler then applies in the same process. Run 3: 21 requests. |
| `budgets` | `perf.sh`: all 7 budgets met on the recorded reference machine (every machine condition of the reference equal). See the table below. |
| `make_test` | 515 Cargo tests passed, 0 failed, 0 ignored (61 result groups). E2E `9 passed, 0 failed, 0 skipped`, including the 36 Linux-language scripts and `tune.sh` against the reference; patch-queue model 4,202 states; quick benchmark completed. |
| `make_asan` | Sanitizer host profile qualified; E2E with the ASan/UBSan host `9 passed, 0 failed, 0 skipped`. |
| `evidence` | `check_evidence.py`: 576 references, 0 unresolved; 99 planned keys, 0 mismatches; 150 `E_`, 4 `W_`, 15 `TRAP_` names, none without a test mention. |

| Budget ([protocol](../../bench/LINUX-APPLICATIONS.md)) | Target | Run 3 |
|---|---:|---:|
| Game input-to-visible p95 | ≤ 50 ms | 16.91 ms (median 15.43, max 17.69, 24 samples) |
| HTTP server median throughput | ≥ 100 req/s | 18,294 req/s |
| HTTP request p95 | ≤ 100 ms | 0.15 ms |
| CLI startup p95 | ≤ 100 ms | 1.91 ms |
| Word-count elapsed p95 | ≤ 3000 ms | 12.62 ms |
| Word-count peak RSS | ≤ 131072 KiB | 30,836 KiB |
| Handler edit to visible response p95 | ≤ 3000 ms | 302.09 ms |

**Platform.** Linux 7.3.6 x86-64 (desktop session: Hyprland with XWayland), Intel Core Ultra 7 255H (16 logical CPUs), glibc 2.44, GCC 16.2.1, Clang 23.1.5, Rust/Cargo 1.100.1, Python 3.14.10, GNU Make 4.4.1, bubblewrap 0.13.1, SDL2 2.32.74, libX11 1.8.14, libXtst 1.2.6, libpulse-simple 17.0. One OS account (UID 1000, not root); each install used a fresh `HOME` and prefix. The full machine-readable record, with every gate's summary, is printed by `release.sh` and written to `build/release-linux-1.0/record.json`.

### Attempts on `85f8c8d`

| Run (UTC) | Result | Failed gate and observation |
|---|---|---|
| 1, 07:27–07:40 | 15/16 | `budgets`: game input-to-visible p95 63.81 ms (median 16.00, max 66.25): two of 24 samples near 65 ms. Load average about 6 from concurrent agent builds; `perf.sh` pins all benchmark processes to one CPU. All other budgets met. `tune.sh` inside `make test` of the same run met all 7 budgets. Five standalone `perf.sh` runs afterwards (load about 2): game p95 16.2–16.4 ms, max ≤ 16.8 ms, all budgets met. [tk-dde641](../../.tickets/tk-dde641.md). |
| 2, 07:41–07:53 | 15/16 | `budgets`: the benchmark aborted before measuring: `game window not found` on Xvfb display `:0`, although the provider reported the window open. The desktop's XWayland socket `/tmp/.X11-unix/X0` was missing, so every Xvfb started with `-displayfd` selected display 0. `game.sh` and `tune.sh` in the same run passed. [tk-a1cf85](../../.tickets/tk-a1cf85.md). |
| 3, 07:54–08:05 | 16/16 | — (the qualifying run above) |

### Limits of the Linux 1.0 qualification

- **One workstation, one account.** The "clean profile" is a fresh `HOME` and user-owned prefix on the recorded machine, with the checkout hidden by bubblewrap for outside-checkout runs. No freshly imaged OS, other distribution, CPU, libc build or compiler is qualified. The host must still pass its native-stack qualification on any other profile.
- **Budgets are not robust to load.** The game p95 budget missed once under concurrent load (run 1); see the [measurement conditions and oracle delay](../../bench/LINUX-APPLICATIONS.md#game-timing-and-load). In run 2, the benchmark's private display collided with the desktop's `:0`. The qualifying run does not establish a bound under those conditions. The budgets describe this software on this machine, not other desktops, GPUs or production traffic.
- **The applications are examples.** The HTTP server is a loopback example with at most two connections and no request bodies. The game runs on Xvfb with captured PCM in the gates; audible playback and a physical display are covered only by the guide's manual instructions and the separate `sound-playback.sh` case.
- **Earlier limits stand.** The managed two-principal boundary, disk-backed recovery and their limits are those of the v0.2.0–v0.6.0 records below; this release did not rerun `make test-managed` or the reboot fixture. The separate compile-time execution idea (tk-3cd2e8) has no bearing on this decision.

## v0.6.0 release — qualified

**Decision: v0.6.0 is release-qualified for the disk-backed cold restart of [`DESIGN.md` §10.5](../../DESIGN.md#105-v06-disk-backed-cold-restart) (A58) only, on the one recorded x86-64 QEMU guest, ext4 filesystem and virtual-disk combination below.** Every gate ran on candidate `946f1e4574aa46131a5e10507162f13613e39647` in a clean linked worktree. `git status --porcelain` was empty before and after every gate. The candidate was recorded on the release ticket before the first gate started. The later commit that adds this record changes only documentation. Product version 0.6.0 (`compiler/Cargo.toml`, `compiler/Cargo.lock`, `bench/latency/Cargo.lock`, set on the candidate before testing). Runtime ABI remains 1 and managed wire remains 2. The checkpoint, cell-journal and control-ledger formats are unchanged. Since the v0.5.0 candidate, product code changed only through the [post-v0.5 audit fixes](#v05-post-release-audit): the managed client, `prepare` and the qualification checker, with no change under `runtime/src/`. v0.6 itself adds test equipment under `tests/reboot/` and documentation. The production host is byte-identical to the v0.5.0 host. This is no physical power-loss claim.

**Prerequisites.** All predecessors of this decision are `done`, and every integration commit named in their closing notes is an ancestor of the candidate. Independent oracle: `1b1f4f1` (tk-928ed1). Guest fixture: `6059d5a`/`ac96699` (tk-c208da). Orderly cold restart: `91ff8a0` (tk-dced2b). External guest cut: `88c4a70`/`dc0d799` (tk-28459a). Oracle ledger framing and same-IR source fixes: `95c30ac` (tk-d8b746, tk-db06b8). Two-UID rerun: `daa1b5f`/`f7c212d` (tk-235579). Post-v0.5 fixes `7d1f4c9`, `668ff93`, `0fbdda6`, `13927e4`. Release base: `main` at `26cd989`.

**Review finding fixed before the candidate was frozen.** tk-28459a required an external cut after an acknowledged **approved** change, but only the pending, lost-reply and never-sent cuts had been implemented. No operator decision had crossed a guest cut. [tk-80a49a](../../.tickets/tk-80a49a.md) (`26cd989`) adds the `unclean_approved` case to the fixture, the guest driver and `unclean.py`, plus a self-test mutation that loses the approved decision. It also fixes an operator-precedence bug in the oracle's capability-parent check, which passed unconditionally when no repair existed.

**Platform.** Outer host unchanged from v0.5.0: Linux 7.2.15 x86-64, Intel Core Ultra 7 255H (16 logical CPUs), glibc 2.44, GCC 16.2.1, Clang 23.1.3, Rust/Cargo 1.100.1, Python 3.14.8, QEMU 11.1.2 with KVM. The outer host needs no root. **Executables** (SHA-256 prefix): debug CLI `39ba1dc4984f`, `zornd` `43cc65f79221`; production host `ecbf384d6253` (profile `ebdad6b7e4da`), identical to the v0.5.0 host; ASan/UBSan host `0066504f69bf`; GCC host `ecbf384d6253`; Clang host `bb53638dd131`.

**Guest and disks** ([fixture](../reboot/README.md)). Base image `Arch-Linux-x86_64-cloudimg-20261201.633489.qcow2`, SHA-256 `5f4797b16fa8…`; prepared image `69a53d0a0e8b59af0d90f00131080b39d1d4887e31d4a3b69417a105c57e0678` (pinned glibc `2.44+r50+g1848099f063e-1`, gcc `16.2.1+r23`, bubblewrap `0.13.1-1`; package manifest `a32ecf96bc1c…`); guest kernel `7.3.6-arch1-2`; the guest's loader/libc/libm build IDs equal the outer host's (`c609e8ec…`, `d320029a…`, `0bfcc019…`). Every run used a fresh private `mkdtemp` directory with a new qcow2 overlay of the prepared image and a **new** 1 GiB raw ext4 store disk (`mkfs.ext4 -U <fresh UUID> -L zorn-store`, no lazy init). QEMU flags: `-machine q35,accel=kvm -cpu host -smp 2 -m 2048 -no-reboot`; both disks virtio-blk; store `cache.direct=off,cache.no-flush=off` (guest flushes reach the host). Guest mount `ext4 defaults` (journal barriers). Read-only 9p source share; no writable host share. An orderly stop is `systemctl poweroff` inside the guest. An external stop is `SIGKILL` to QEMU, so no guest sync or shutdown hook runs. **Principals** in the guest: operator UID 1000 and agent UID 100000 (first subordinate UID). The production supervisor, worker sandbox and §8.5.1 isolation are unchanged. Each reopen starts `zornd` without `--initial` on a freshly created socketpair.

| Reboot gate on `946f1e4` | Observed result |
|---|---|
| `python3 -B tests/reboot/oracle.py --self-test` | `ok`, 19 checks: 5 valid cases accepted (`clean`, `unclean_pending`, `unclean_approved`, `unclean_lost_reply`, `unclean_never_sent`). 13 mutations rejected with the named reason: duplicate same-IR repair, lost acknowledged commit, unapproved grant, approved decision lost across the cut, reinitialized state, ledger row hashed without `]`, reused boot ID, another disk, lost reply without a published commit, resubmission, checkpoint without its journal row, never-sent submission and substituted nonce. Plus the same-IR head with the seed source accepted. No QEMU, CLI or compiler. |
| `python3 -B tests/reboot/vm.py --check --cache /nonexistent`, `--check-identities 1000 1000` | Both exit 2 with a structured error before any boot. |
| `python3 -B tests/reboot/vm.py --smoke` | `ok`, 18 checks over three boots `b19a683e…`, `026bb1a6…`, `4a8cf5f9…` (orderly, live `SIGKILL`, orderly) on store UUID `bccea06a-7679-4038-8393-53a2a50b7615`. |
| `python3 -B tests/reboot/clean.py` | `ok`, 26 checks, oracle accepted `clean`. Seeded once, then reopened twice: boots `2c9962ef…` (seed), `0f9f837b…`, `ae8896a8…`, all orderly, store `db8e00e6-2124-432a-998e-78bc60cbd3b6` on all three. Root commit 2 (`48c9c707…`). The same-IR repair committed as commit 4, gen 2, parent 2, same `ir_hash`, marker 41 → 42, proposal `82acaa03…`. The `log` capability stayed pending and committed after exact approval as commit 6, gen 3, parent 4, `623bebdb…`, grants `["log"]`, proposal `7c47f338…`. Request checkpoint `7.zornstate`, 214 bytes, tick 26. Both reopens: head 6, grants `["log"]`, marker 42, `restored_tick` 26, both receipts at their original commits; read-only lookups published nothing. |
| `python3 -B tests/reboot/unclean.py` | `ok`, 4/4 cases. Each case used its own new disk, one external cut and two reopens. The surviving journals were captured read-only before the daemon started; the second reopen saw the same bytes as the first. Oracle accepted each transcript. |

| Unclean case | Store UUID / boots (cut, reopen, reopen) | Acknowledged before the cut | After both reopens |
|---|---|---|---|
| `unclean_pending` | `f417bfa9…` / `605469b2…`, `8e037c6e…`, `4776a2a0…` | repair committed (commit 4, gen 2); capability queried `unknown_proposal`, then submitted `pending`; request checkpoint tick 17, 214 B | head 4, grants `[]`, marker 42, `restored_tick` 17; repair committed at 4, capability still `pending`, no approval or finish row |
| `unclean_approved` | `103aa6a9…` / `d76e04b9…`, `bdabd2bd…`, `19d71d17…` | repair commit 4; capability `pending`, operator approval acknowledged, receipt committed (commit 6, gen 3); request checkpoint tick 29, 214 B | head 6, grants `["log"]`, marker 42, `restored_tick` 29; both receipts at their original commits, exactly one `operator_approve` row |
| `unclean_lost_reply` | `dfe03164…` / `d1f29925…`, `d2b1ef0a…`, `6b421b52…` | real `submit` whose reply was discarded on the delegated stream: client `E_TRANSPORT` with the proposal ID; the operator observed the published commit 4 | head 4, marker 42, the receipt looked up as committed at 4 on each reopen; one journal row, no resubmission |
| `unclean_never_sent` | `9e9133ab…` / `3895e3fc…`, `a0d5cd2d…`, `70f6fcfe…` | nothing submitted | head 2 (root), marker 41; the would-be proposal ID stays `unknown_proposal`, no intent row |

All unclean boots ran under UIDs 1000/100000, the same host `ecbf384d6253…` and the same prepared image. Every surviving capture ended with complete rows (no torn tail on these runs).

| Retained gate on `946f1e4` | Observed result |
|---|---|
| `make test` | 475 Cargo tests passed, 0 failed, 0 ignored, no `skipped:` note (60 result groups). Standalone E2E `8 passed, 0 failed, 0 skipped`; patch-queue model 4,202 states; quick benchmark completed. |
| `make asan` | Passed; sanitizer host profile qualified; standalone E2E with that host 8/8, 0 skipped. |
| `make -C runtime check-compilers` | Passed; GCC and Clang production host profiles qualified. |
| `make test-managed` (production host) | `ok: true`, **302 checks passed**, 0 failed, 0 skipped; scenarios `boundary`, `limits`, `recovery`, `projects`, `array_extents`, `prepared`. |
| `ZORN_HOST=runtime/build/asan/zorn-host make test-managed` | `ok: true`, **302 checks passed**, 0 skipped, same six scenarios; no sanitizer marker in any daemon log. |
| `make test-projects`, then with the ASan/UBSan host | 9 of 9 `PASS` lines in each profile, no skip. |
| `make test-array-extents`, then with the ASan/UBSan host | 14 of 14 `PASS` lines in each profile, no skip. |
| `python3 -B tests/projects/managed_prepare/oracle.py --reference` / `--candidate` | Both `ok`, 10 of 10 self-check mutants rejected in each. |
| `examples/managed-counter/run.sh` | Exit 0, `Demo complete`; operator host UID 1000, agent host UID 100000. |
| Standalone foreign-UID case | `rpc: foreign_uid ok` without a `SKIP` line for `build`, `build/asan`, `build/gcc` and `build/clang`, in the user namespace of the [v0.2.0 record](#v020-release--qualified). |
| `python3 -B tests/verification/check_evidence.py` | 576 references checked, 0 unresolved; 99 planned keys, 0 mismatches; 139 `E_`, 4 `W_`, 15 `TRAP_` names, none without a test mention. |

The session ran with `NoNewPrivs: 0` as UID 1000, without root or `sudo`. No result was carried over from an earlier revision. The record commit also corrects the operator runbook in [`examples/managed-counter/README.md`](../../examples/managed-counter/README.md). That runbook said `--initial` on a nonempty store "would replace the recovered identity and user data". In fact the ledger refuses a different seed (`seed identity mismatch`) and never re-seeds an existing store.

### Limits of the v0.6.0 qualification

- **One recorded combination.** One QEMU/KVM version, guest kernel, glibc build, ext4 with default mount options, and virtio-blk raw disk. No other CPU, libc, kernel, storage controller or filesystem is qualified.
- **Loss of the guest, not of the host.** An external `SIGKILL` of QEMU discards guest RAM and the guest page cache. The store image lived in the outer host's private temp directory, which on the recording host is a tmpfs. That file and the host page cache survive the stop. A write the guest had issued to the virtual disk therefore persisted whether or not it was flushed. The run proves that the supervisor's acknowledgements follow its writes to the disk. It does **not** exercise flush ordering, a volatile disk cache, torn sectors or physical power loss.
- **Causal cut points only.** Each cut follows an observed acknowledgement. No cut was placed inside a write, so the "surviving valid prefix" rule was checked on complete journals only. The oracle self-test covers torn tails synthetically.
- **One program and one cell.** The marker fixture and the managed counter on one machine. The 64 MiB per-domain quota is not the bound here; the 1 GiB filesystem is. The v0.5.0 handoff limits and the §7.8 fault-injection, hardware and sandboxing limits of the [v0.2.0 record](#limits-of-this-qualification) still apply.

At qualification no later release was assigned. §10.2 remains research.

## v0.5 post-release audit

Review base: integrated `0b123d1`, after the qualified `58e5d83` candidate below. The following are corrections, **not another release qualification**. The tickets record the integrated changes and the checks run on them:

- [Verified work-queue handoff](../../.tickets/tk-235579.md): submit the reviewed params, not an edit re-read from the workspace. Keep its nonce; look up an uncertain receipt before deciding to submit. Reconcile and freeze a pristine base before reapplying a stale edit.
- [Managed client correlation](../../.tickets/tk-55e17f.md) and [missing ledger source](../../.tickets/tk-942b99.md): distinguish an unconfirmed reply from an authoritative refusal, and store corruption from ordinary recovery.
- [Offline migration option](../../.tickets/tk-459421.md): an empty `--migrate` operand is a usage error, not a failed filesystem read.
- [Native qualification record](../../.tickets/tk-f7a4ff.md): a failed checker launch must not leave the previous record in place.

The integrated audit ran 55 CLI, wire, ledger, service and recovery tests, 23 stack-qualification tests, and both 50-case offline oracles. The published nonce step preserved `u64::MAX` and UTF-8 and refused to replace an existing request. The normal and sanitizer host binaries qualified, but **both** `make test-managed` invocations in that audit session stopped before any scenario: the session's `NoNewPrivs: 1` prevented subordinate UID/GID mapping. That session was a preflight refusal, not a pass; [the rerun below](../../.tickets/tk-235579.md) completed the two-UID gates.

### Two-UID rerun of the audit fixes

The rerun ran on integrated `0756d09c9d2453959c8c355bdd75651aec99e611`, a merge of the audited `ba89c8331832e69af13f4110c31dccc7a418f60b` with the independent cold-restart oracle `1b1f4f13bcdcacbe418ec513c76b04b2b80e5110` (which adds only `tests/reboot/`), in a clean linked worktree; `git status --porcelain` was empty before and after both gates. The operator session was unprivileged (UID 1000, `NoNewPrivs: 0`, no root, no `sudo`). The agent was mapped through the setcap `newuidmap`/`newgidmap` helpers from the operator's first subordinate range (`100000:65536`), exactly as the launcher requires. The automation shell's children carry `NoNewPrivs: 1`, so the gates ran from the operator's user systemd manager; no launcher check, sandbox or principal identity was relaxed.

| Gate on `0756d9c` | Observed result |
|---|---|
| `make test-managed` (production host) | `ok: true`, **302 checks passed**, 0 failed, 0 skipped; scenarios `boundary`, `limits`, `recovery`, `projects`, `array_extents`, `prepared`. The 42 `prepared` checks include `workspace changed after verification: submitted params still match the reviewed patch` and `a repeated submit block keeps the original nonce and receipt`. |
| `ZORN_HOST=runtime/build/asan/zorn-host make test-managed` | `ok: true`, **302 checks passed**, 0 failed, 0 skipped, same six scenarios and 42 `prepared` checks; no sanitizer marker in any daemon log. |

**Host identity.** Production host `runtime/build/zorn-host`, SHA-256 `ecbf384d6253cb0d6a5e041b6c63ceb5cac4d3c55346f95f6c4f97f76c43e279`. ASan/UBSan host `runtime/build/asan/zorn-host`, SHA-256 `9fe207497c3f28bfc4daef206e6ca1a8664efd6ac6312994100394a26d67ab47`. The `prepared` scenario observed the `zorn-host` process in `/proc/<pid>/exe` at the kit copy and compared it byte for byte with the selected binary.

The gate compares values but does not print them. A separate evidence run at the same SHA used a detached throwaway worktree with `print` lines added to `prepared.py` and nothing else; it passed 302/302 and streamed the values below. It is evidence for the values, not a gate result.

| Observed on `0756d9c` | Value |
|---|---|
| Operator and agent UIDs | `[1000, 100000]`, both asserted distinct and unprivileged |
| Selected host at the `prepared` run | `zorn-host` pid 2756133, `/tmp/zorn-managed.*/operator/bin/zorn-host`, SHA-256 `ecbf384d…` |
| Workspace drift after verify | submitted source equal to the saved verify source (`sha256 a9daac20…`), base commit 2 at `6cfe4fec…`, nonce `20475ec15a67fe9d74bb03ff4036cb85` |
| Repeated submit block | same nonce, same receipt, head/grants/state/journals unchanged, exactly one commit row |
| FIFO receipt | committed, commit 4, generation 2, proposal `124295d6…`; journal seq 4, parent 2, `ir_hash c3f58771…`, no grant |
| Old params at the same hash | base commit 2 refused at head commit 6, both at `ir_hash 6cfe4fec…` |
| Approved capability receipt | committed, commit 8, generation 4, proposal `8af797f3…`, facts `(8, 7acb6fb5…, [log], 8fe98006…)` |
| Lost reply recovered after `SIGKILL` | committed, commit 10, generation 5, proposal `0c8eea41…`, nonce `30526751ee899a236d7c069732d4592d`; exactly one journal row seq 10, parent 8, `ir_hash 6913eda6…`, grants `[log]` |
| Durable reopen | commit 10 at `6913eda6…`, grants `[log]`, state `items [0, 0, 33, 404]`, head 2, len 2, rejected 0 |

This is a rerun of the audit fixes, not a new v0.5.0 qualification; the v0.5.0 record below remains historical.

The [next proof](../../DESIGN.md#105-v06-disk-backed-cold-restart) starts with a disk-backed Linux guest and an independent state/receipt oracle. No guest reboot or physical power-cut result is claimed here.

## v0.5.0 release — qualified

**Decision: v0.5.0 is release-qualified on the x86-64 Linux/glibc profile below, for the exact-base managed handoff of [`DESIGN.md` §10.4](../../DESIGN.md#104-v05-exact-base-managed-handoff) (A54) only.** Every gate ran on candidate `58e5d834e3713fc6b516dbf37ea2d2225e1cc254` in a clean linked worktree. `git status --porcelain` was empty before and after the gates. The candidate was recorded on the release ticket before the first gate started. The later commit that adds this record changes only documentation. Product version 0.5.0 (`compiler/Cargo.toml`, `compiler/Cargo.lock`, `bench/latency/Cargo.lock`, set on the candidate before testing; build manifests record `compiler_version` 0.5.0). Runtime ABI remains 1, managed wire remains 2 and the checkpoint layout is unchanged. v0.5 changed no file under `runtime/`. The new command is local `zorn prepare`. There is no new managed method, no new language feature and no latency claim.

**Prerequisites.** All 5 predecessors of this decision are `done`, and every integration commit named in their closing notes is an ancestor of the candidate. Pristine-workspace base check: `e179e81`/`2a439f5` (tk-aeb065). Independent offline oracle: `d5cee19` (tk-131d25). `prepare`: `e4b28f9` (tk-9d3d84). Two-UID handoff proof and runbook: `604bebd` (tk-ac2246). Post-v0.4 resize recovery rerun: `777d2a4` on `87e9ae5` (tk-849a13). Release base: `main` at `5f7e6d77e86d`.

**Platform.** Unchanged from v0.4.0: Linux 7.2.15 x86-64, Intel Core Ultra 7 255H (16 logical CPUs), glibc 2.44, GCC 16.2.1, Clang 23.1.3, Rust/Cargo 1.100.1, Python 3.14.8, bubblewrap 0.13.1, util-linux 2.42.4. **Principals:** operator UID 1000, agent UID 100000 (first subordinate UID), mapped through the setcap `newuidmap`/`newgidmap` helpers from a session with `NoNewPrivs: 0`. Both UIDs are logged by the launcher and asserted by the `prepared` scenario. **Executables** (SHA-256 prefix): debug CLI `d977f3bc047f`; production host `ecbf384d6253`, byte-identical to the v0.4.0 and v0.3.0 hosts; ASan/UBSan host `fd662a650e81`; GCC host `ecbf384d6253`; Clang host `bb53638dd131`. The frozen v0.3.0 control was rebuilt offline from `fa021db2da86` (tree `e7a2ef48b74c`, 1,161 source files verified): CLI `a2f3517367dd…`, host `ecbf384d6253…`.

**The handoff on live programs.** The `prepared` scenario (`tests/e2e/managed/prepared.py`) runs the four [`prepared-*` runbook blocks](../../examples/work-queue/README.md#prepared-handoff-zorn-prepare) verbatim as the agent UID. Only the agent kit's `zorn` is on `PATH`. The scenario starts from the frozen v0.3 FIFO seed. The gate compares these values but does not print them. To record them, a separate run used a throwaway detached worktree at the candidate SHA with the production host. It added a single `print` line to `prepared.py` and nothing else. That run also passed 301/301. It is evidence for the values below, not a gate result.

| Step | Saved `source` pair | Prepared change | Receipt | Journal commit |
|---|---|---|---|---|
| FIFO edit | commit 2, `6cfe4fec…` (seed) | `work_queue.step` dequeues | committed, commit 4, gen 2 | seq 4, parent 2, `c3f58771…`, no grant |
| Stale pristine copy | fresh reply at commit 4, pristine copy still the seed | — | — (`E_PATCH_STALE_BASE` locally, `expected` `c3f58771…`, `actual` `6cfe4fec…`; nothing sent) | none |
| Reconciled revert | commit 4, `c3f58771…` | step restored | committed, commit 6, gen 3 | seq 6, parent 4, `6cfe4fec…` again |
| Old params, same hash | commit 2, `6cfe4fec…` (head is commit 6 at the same hash) | the commit-2 params, prepared again locally | `E_PATCH_STALE_BASE` for `verify` and `submit`, no receipt | none |
| Capability edit | commit 6, `6cfe4fec…` | log job 404, `extern zorn_log_i64` | pending, then committed after exact approval, commit 8, gen 4 | seq 8, parent 6, `7acb6fb5…`, grants `[log]` |
| Lost submit reply | commit 8, `7acb6fb5…` | dequeue, extern removed | reconciled after a daemon `kill -9` with the same params and nonce: committed, commit 10, gen 5 | seq 10, parent 8, `6913eda6…`, grants `[log]` (exactly one row) |

The published `HEAD` file read `10`. After the durable reopen the head was commit 10 at `6913eda6…`, with grants `[log]` and state hash `8fe98006…` (the v0.3 FIFO schema, unchanged by every step). The state was `items [0, 0, 33, 404]`, head 2, len 2, rejected 0, i.e. FIFO `[33, 404]`. No store file contains a workspace path.

| Check on the candidate | Observed result |
|---|---|
| `python3 -B tests/projects/managed_prepare/oracle.py --reference` | `ok`. Pinned programs, hashes and canonical forms (`seed` `36315656…`, `live` `bfc6b79c…`, `edited` `6c00fdc2…`, `stale_edited` `a4dbfe50…`, `eight` `3cfb8764…`) were proved with existing commands only. The stale-workspace `diff` would revert `work_queue.step`. 10 of 10 self-check mutants were rejected. |
| `python3 -B tests/projects/managed_prepare/oracle.py --candidate` | `ok`. `prepare` matches all 50 pinned cases in text and `--json` mode, including commit 9007199254740993 and `u64::MAX` without rounding, a 16 MiB reply, the 1 MiB UTF-8 source bound, the stale workspace and repeated or denied options. 10 of 10 self-check mutants were rejected. |
| `make test-managed` (default production host) | `ok: true`, **301 checks passed**, 0 skipped; scenarios `boundary`, `limits`, `recovery`, `projects`, `array_extents`, `prepared`. The 41 `prepared` checks match the table above: exact verify/submit key sets copied from the saved reply, and a patch equal to the ordinary `diff`. Verify alone leaves head, grants, state and journals unchanged. Offline `prepare` is byte-repeatable. The operator review shows the exact prepared source and base. A stale pristine copy is refused before sending. Same-hash old params are refused at a later commit. A capability stays pending until its exact proposal ID is approved. A lost reply reconciles to one durable commit. The service never received a workspace path. The 44 `array extents` checks still pass, including the post-v0.4 HEAD-publication recovery regression `receipt matches the published commit and its parent`. |
| `ZORN_HOST=runtime/build/asan/zorn-host make test-managed` | `ok: true`, **301 checks passed**, 0 skipped, same six scenarios. No sanitizer marker in any daemon log (the gate fails on one). |
| `make test-array-extents`, then with the ASan/UBSan host | 14 of 14 `PASS` lines in each profile, no skip, report `v04-array-extents-standalone`. Same cases and generations as v0.4.0: `v03_control`, `old_store`, `reopen_v03_store`, `adopt_same_layout` gen 3, both refused resizes, `resize_trapping_migration` `TRAP_INDEX_OOB`, `resize_failed_probation` burnt gen 4, `resize_success` gen 5, `snapshot_rollback` gen 6 → 7, `fill_drain_reuse`, `checkpoint_restart`, `inputs_unchanged`. Observed host `exe` and euid 1000 match the selected binary. |
| `make test-projects`, then with the ASan/UBSan host | 9 of 9 `PASS` lines in each profile, no skip. |
| `examples/managed-counter/run.sh` | Exit 0, `Demo complete`; operator host UID 1000, agent host UID 100000. |
| `make test` | 472 Cargo tests passed, 0 failed, 0 ignored, no `skipped:` note (60 result groups). Among them are the post-v0.4 compiler regressions `borrowing_an_extent_in_a_migration_requires_a_live_source` (migration/move), `assigning_a_large_repeat_keeps_only_the_element_across_place_evaluation` and `repeats_poll_at_the_4096_element_boundary` (large repeat). Standalone E2E `8 passed, 0 failed, 0 skipped`; patch-queue model 4,202 states; 11 benchmark report tests; quick benchmark completed. |
| `make asan` | Passed; sanitizer host profile qualified; standalone E2E with that host 8/8, 0 skipped. |
| `make -C runtime check-compilers` | Passed; GCC and Clang production host profiles qualified. |
| Standalone foreign-UID case | `rpc: foreign_uid ok` without a `SKIP` line for `build`, `build/asan`, `build/gcc` and `build/clang`, in the user namespace shown in the [v0.2.0 record](#v020-release--qualified). The non-root runtime suites skip it, as before. |
| `python3 -B tests/verification/check_evidence.py` | 576 references checked, 0 unresolved; 99 planned keys, 0 mismatches; 139 `E_`, 4 `W_`, 15 `TRAP_` names, none without a test mention. |

The normal run (`make test`, `make test-projects`, `make test-array-extents`, `make test-managed`) and the sanitized run (`make asan` and the three `ZORN_HOST=runtime/build/asan/zorn-host` gates) are recorded separately above. No result was carried over from an earlier revision. The record commit also drops the "unreleased" marker from the executed runbook heading and from `SKILL.md`, so `make test-managed` (301/301, 0 skipped) and the standalone E2E suite (8/8, 0 skipped) were run again on it.

### The v0.5.0 handoff contract

An agent saves one `managed source --json` reply and a read-only copy of the unedited project before editing. `zorn prepare REPLY.json PRISTINE EDITED [--migrate FILE] [--nonce HEX]` then prints exactly the existing `verify` params, or the `submit` params with the agent's own nonce. The agent sends that file unchanged. [The runbook](../../examples/work-queue/README.md#prepared-handoff-zorn-prepare) has the copyable save, verify, submit and reconcile steps. The manual procedure remains valid.

- `prepare` is offline. It has no socket, no target, no compiler run, no file writes, no nonce generation and no grants. Its params contain no path, receipt or approval.
- A pristine copy that does not check to the saved hash is `E_PATCH_STALE_BASE` (exit 1) before the edit is read. Reconcile the copy, save a fresh reply and reapply the edit. Same hash with different text is `E_USAGE`.
- The commit number is copied from the reply, never inferred. Local success does not mean the base is current: params for an old commit are prepared, and then refused by the service with `E_PATCH_STALE_BASE`, even when the head has returned to the same hash.
- A lost submit reply is reconciled by resending the retained params with the **same** nonce. A new nonce is a different proposal.
- A capability stays pending until the operator approves that exact proposal ID. Frame limits, caps, probation and commit are still decided only by the managed service.

### Limits of the v0.5.0 qualification

- **Consistency, not authentication.** The pristine check proves that the unedited copy is the saved live program. It does not prove where the edit came from or that the saved reply is still current. The service is still the only authority on the current pair.
- **No merge.** A stale workspace is refused, not rebased. An edit that adds a declaration away from the merge position commits with `reordered: true`. The live program then differs from the project, and the next `prepare` from that project correctly fails as stale. The runbook says to place added declarations at the end of the last member and check `diff --json` `result.reordered`.
- **Evidence on one program.** The handoff was shown for the FIFO work queue on one toolchain and machine. No remote `prepare`, authenticated receipt, alternate backend, speed guarantee or second cell. The v0.4.0 and v0.3.0 limits and the §7.8 fault-injection, hardware and sandboxing limits of the [v0.2.0 record](#limits-of-this-qualification) still apply.

At qualification no later release was assigned. §10.2 remains research.

## v0.4.0 release — qualified

**Decision: v0.4.0 is release-qualified on the x86-64 Linux/glibc profile below, for the fixed-array extent contract of [`DESIGN.md` §10.3](../../DESIGN.md#103-v04-fixed-array-extents) (A53) only.** Every check ran on candidate `7617a71f77a2003930d0b85989319f9cfb00bc86` in a clean linked worktree; `git status --porcelain` was empty before and after the gates. The later commit that adds this record changes only documentation. Product version 0.4.0 (`compiler/Cargo.toml`, `compiler/Cargo.lock`, `bench/latency/Cargo.lock`, set on the candidate before testing); runtime ABI remains 1; managed wire remains 2; checkpoint layout unchanged. No new target, latency or language claim beyond `p.len` and `[e; _]`.

**Prerequisites.** All 6 v0.4 predecessors of this decision are `done`, and every integration commit named in their closing notes is an ancestor of the candidate: old-writer control `19852d4` (tk-3d5f50), `.len` places `a80cc61`/`f847c44` (tk-a72367), contextual repeat `5920532`/`e690bd4` (tk-889cf2), single-extent FIFO and oracle `b8c4bc6` (tk-28a925), standalone upgrade and resize `16ea8af` (tk-9e0f82), two-UID resize `6eef6fe`/`00d61bc` (tk-272fbd). Release base: `main` at `56ccd5b29b75`.

**Platform.** Unchanged from v0.3.0: Linux 7.2.15 x86-64, Intel Core Ultra 7 255H (16 logical CPUs), glibc 2.44, GCC 16.2.1, Clang 23.1.3, Rust/Cargo 1.100.1, Python 3.14.8, bubblewrap 0.13.1, util-linux 2.42.4. **Principals:** operator UID 1000, agent UID 100000 (first subordinate UID, logged by the launcher and by the `array_extents` scenario), mapped through the setcap `newuidmap`/`newgidmap` helpers from a session with `NoNewPrivs: 0`. **Executables** (SHA-256 prefix): debug CLI `f3d8db3fef47`, release CLI `ced3cbf6f198`, production host `ecbf384d6253`, ASan/UBSan host `22d7f476a71f`. **Frozen baseline:** v0.3.0 tools rebuilt offline from `fa021db2da86` (tree `e7a2ef48b74c`, 1,161 source files verified): CLI `29691298206a…`, host `ecbf384d6253…`. The candidate's production host is byte-identical to the v0.3.0 host: v0.4 changed no runtime code.

**The one-literal change.** [`examples/work-queue/with-extents/`](../../examples/work-queue/with-extents/) declares `items: [i64; 4]` once; operations and invariants read `q.items.len`, `init` returns `QueueState { items: [0; _], … }`. Growing the queue edits exactly that line in `types.zorn` (`tests/projects/work_queue/extents/four.zorn` and `eight.zorn` differ in line 7 only). [`migrate_capacity.zorn`](../../examples/work-queue/with-extents/migrate_capacity.zorn) builds `next` with `[0; _]` (new extent) and reads `old.items[(old.head + i) % old.items.len]` (old extent).

| Program | `ir_hash` | `QueueState` hash | Size |
|---|---|---|---:|
| v0.3.0 seed `tests/projects/work_queue/expected.zorn` (checked by the candidate) | `6cfe4fec…` (unchanged) | `8fe98006…` | 56 |
| v0.4 four-slot spelling `extents/four.zorn` | `36315656…` | `8fe98006…` (same schema) | 56 |
| v0.4 eight-slot resize `extents/eight.zorn` | `3cfb8764…` | `37ebd1f0…` (changed) | 88 |

| Check on the candidate | Observed result |
|---|---|
| `make test-array-extents` (default production host) | 14 of 14 `PASS` lines, no skip, report `v04-array-extents-standalone`. `v03_control` (the frozen v0.3.0 control passes with this candidate); `old_store` (v0.3.0 writes gen 2, wrapped queue `[55, 66, 0, 44]` head 3, checkpoint); `reopen_v03_store` (candidate reader restores it); `adopt_same_layout` (gen 3 at `36315656…` keeps state hash `8fe98006…` and state); `resize_without_migration` `E_MIGRATE_UNDERIVABLE` and `resize_wrong_source_hash` `E_PATCH_HASH_MISMATCH`, nothing sent, journal byte-identical; `resize_trapping_migration` `E_MIGRATION_TRAP`/`TRAP_INDEX_OOB` and `resize_failed_probation` `E_PROBATION_TRAP` (gen 4 rolled back), gen 3 and state kept; `resize_success` gen 3 → 5, `8fe98006…` → `37ebd1f0…`, `[55, 66, -7, 44]` head 3 → `[44, 55, 66, -7, …]` head 0; `snapshot_rollback` (gen 6 restores the pre-resize snapshot, resized again at gen 7); `fill_drain_reuse` (eighth job accepted, ninth refused, freed slots reused); `checkpoint_restart` (`kill -9`, restore, FIFO order); inputs unchanged. Observed host `exe` and euid 1000 match the selected binary. |
| `ZORN_HOST=runtime/build/asan/zorn-host make test-array-extents` | Same 14 of 14 with the ASan/UBSan host. |
| `make test-projects`, then with the ASan/UBSan host | 9 of 9 `PASS` lines in each profile, no skip; the v0.3 FIFO oracle (`ir_hash 6cfe4fec…`, `malformed_member` at `queue/operations.zorn:21:73`, bytes 791..803) is unchanged. |
| `make test-managed` (default production host) | `ok: true`, **257 checks passed**, 0 skipped; scenarios `boundary`, `limits`, `recovery`, `projects`, `array_extents`. The 43 `array extents` checks: distinct unprivileged UIDs; frozen v0.3 seed bootstrapped without grants; the agent derives the same-layout adoption and then the resize offline from saved `source` replies; manifest, workspace and migration paths sent as patch text are refused with no read; resize without migration refused offline; stale `commit_id` with the current `ir_hash` refused with head, grants, state and journals unchanged; trapping migration rolled back with a failed receipt; resize committed once across disconnect; wrapped `[44, 55, 66]` with 1 of 4 free becomes 5 of 8 free, reflected `[i64; 8]`; no capability to approve; live source keeps `.len` and `[0; _]`; durable reopen. |
| `ZORN_HOST=runtime/build/asan/zorn-host make test-managed` | `ok: true`, **257 checks passed**, 0 skipped, same five scenarios. |
| `examples/managed-counter/run.sh` | Exit 0, `Demo complete`; operator host UID 1000, agent host UID 100000. |
| `make test` | 451 Cargo tests passed, 0 failed, 0 ignored, no `skipped:` note (59 result groups); standalone E2E `8 passed, 0 failed, 0 skipped`; patch-queue model 4,202 states; 11 benchmark report tests; quick benchmark completed. |
| `make asan` | Passed; sanitizer host profile qualified; standalone E2E with that host 8/8, 0 skipped. |
| `make -C runtime check-compilers` | Passed; GCC and Clang production host profiles qualified. |
| Standalone foreign-UID case | `rpc: foreign_uid ok` without a `SKIP` line for `build`, `build/asan`, `build/gcc` and `build/clang`, in the user namespace shown in the [v0.2.0 record](#v020-release--qualified). The non-root runtime suites skip it, as before. |
| `python3 -B tests/verification/check_evidence.py` | 576 references checked, 0 unresolved; 99 planned keys, 0 mismatches; 139 `E_`, 4 `W_`, 15 `TRAP_` names, none without a test mention. |

The normal run (`make test`, `make test-projects`, `make test-array-extents`, `make test-managed`) and the sanitized run (`make asan` and the three `ZORN_HOST=runtime/build/asan/zorn-host` gates) are recorded separately above. The flaky `recovery.checkpoint_lag` case reported in tk-880976 passed in both managed runs; it is tracked there, not closed by this run.

### v0.4.0 authoring cost

[`bench/project_authoring.py`](../../bench/project_authoring.py) on the candidate's release CLI, run alone after all gates, same machine and method as the [v0.3 measurement](#local-project-authoring-cost) (21 fresh processes per case after one warm-up; the v0.3 FIFO and its documented edit). Other agents' work was running on the machine: one-minute load 4.50 before and 4.30 after the run.

| Command on the FIFO | Median (ms) | p95 (ms) |
|---|---:|---:|
| `check` one file | 2.13 | 2.70 |
| `check` three-member project | 2.08 | 2.72 |
| `pack` project | 2.02 | 2.56 |
| `diff` single-file base → edited project | 5.61 | 6.92 |
| `build` project | 98.64 | 120.36 |

Not comparable with the v0.3 table as a regression measurement: the load differed and there is no latency criterion. These are not managed commit latencies or release thresholds.

### Limits of the v0.4.0 qualification

- **Two expressions, no constants.** `p.len` reads a fixed-array place; `[e; _]` takes its count from a concrete expected type. There are no named constants, `[T; _]` types, array views or runtime resize. Changing an extent still changes the state layout and needs a migration.
- **Newer source needs a newer compiler.** Programs using `.len` on arrays or `[e; _]` (the `context_repeat` IR node) are rejected by a v0.3 compiler; there is no downgrade path. Old v0.3 sources, stored artifacts and checkpoints keep their identities and were read by the candidate.
- **Evidence on one program.** The one-literal resize was shown for the FIFO work queue (four to eight slots) on one toolchain and machine. The v0.3.0 limits (one cell, one namespace, no workspace snapshot, artifact identity on one profile, unchanged managed boundary) and the §7.8 fault-injection, hardware and sandboxing limits of the [v0.2.0 record](#limits-of-this-qualification) still apply.

At qualification no later release was assigned. The later [v0.5.0 qualification](#v050-release--qualified) is a separate decision on another revision. The alternative backend and language proposals in §10.2 remain research.

## v0.4 post-release audit

The [audit ticket](../../.tickets/tk-eb4948.md) records the integrated fixes and the checks run. This is not a new release qualification.

- A migration reading an array extent through a moved binding is rejected. Assigning a repeated element no longer requires a whole-array stack temporary; both repeat spellings poll at the 4096-element boundary. The native regression observes the interrupted state, not just emitted C.
- Typed `call` arguments reject duplicate decoded struct or option fields before dispatch. The managed editing guide now checks the pristine local program before any edit.
- The resize recovery proof cuts after the host publishes its durable `HEAD`, not when part of a journal append becomes readable. It matches the recovered receipt to the unique commit and parent. The FIFO oracle compares the actual reflected slots, including a valid occupied job `0`; JSON `false` is not that job.

The corrected standalone upgrade/resize proof passed all 14 observations with the production host. The managed launcher refused that restricted session (`NoNewPrivs: 1`; subordinate UID mapping unavailable), so the two-UID proof was rerun separately.

### Two-UID resize recovery rerun

The [rerun](../../.tickets/tk-849a13.md) ran on integrated `87e9ae5b73c4bbfe37ee1da481a88702c8d45440` (audit publication; contains `a41274b`, `e53145c`, `d7e32ef`, `8cd3924`) in a clean linked worktree; `git status --porcelain` was empty before and after both gates. It used the standard launcher with no changes to the launcher, gates or preflight. The operator session was unprivileged (`NoNewPrivs: 0`, no root, no `sudo`). The agent was mapped through the setcap `newuidmap`/`newgidmap` helpers from the operator's first subordinate range (`100000:65536`). Platform unchanged from the [v0.4.0 record](#v040-release--qualified): Linux 7.2.15 x86-64, Intel Core Ultra 7 255H (16 logical CPUs), glibc 2.44, GCC 16.2.1, Clang 23.1.3, Cargo 1.100.1, Python 3.14.8, bubblewrap 0.13.1, util-linux 2.42.4. Hosts (SHA-256 prefix): production `ecbf384d6253` (byte-identical to the v0.4.0 host) and ASan/UBSan `c07c1c947194`. Each host has a `.profile` qualification record.

| Gate on `87e9ae5` | Observed result |
|---|---|
| `make test-managed` (production host) | `ok: true`, **260 checks passed**, 0 skipped; scenarios `boundary`, `limits`, `recovery`, `projects`, `array_extents`; 44 `array extents` checks, including `operator uid 1000 and agent uid 100000 are distinct and unprivileged`, `receipt matches the published commit and its parent` and the eight-slot FIFO after recovery and after durable reopen. |
| `ZORN_HOST=runtime/build/asan/zorn-host make test-managed` | `ok: true`, **260 checks passed**, 0 skipped, same five scenarios and 44 `array extents` checks; no sanitizer report in the daemon logs. |

The gate checks compare values but do not print them. To record the actual values, a third run used a throwaway detached worktree at the same SHA with the production host. It added two `print` lines to `array_extents.py` and nothing else; it also passed 260/260. It is evidence for the values below, not a gate result. Before the resize the head was commit 8 (`36315656…`, state `8fe98006…`) with the wrapped four-slot ring `[55, 66, 0, 44]`, head 3, len 3, FIFO `[44, 55, 66]`. The agent's stream was disconnected and the daemon killed after the host published `HEAD`. A fresh delegation then returned receipt `{status: committed, commit_id: 11, generation: 5}`. The journal held exactly one commit record with that proposal note: `seq 11`, `parent 8`, `gen 5`, `migrated: true`, `ir_hash 3cfb8764…`, `base_ir_hash 36315656…`, `state_type_hash 37ebd1f0…`, `grants []`. The published `HEAD` file read `11`. After recovery and after the durable reopen, the state was `items [44, 55, 66, 0, 0, 0, 0, 0]`, head 0, len 3, rejected 2: FIFO `[44, 55, 66]` with 5 of 8 slots free, reflected as `[i64; 8]`. These match `extents/expectations.json`.

Both profiles complete `array_extents` with no skipped check, which closes the open live verification of this audit. This does not qualify v0.5 or any new release. The `recovery.checkpoint_lag` case tracked in tk-880976 passed in all three runs; this rerun does not close that ticket.

## v0.3 post-release audit

Reviewed `0b70f933bb..d7a8b436ce` (19 integrated commits, all eight v0.3 tasks done) and the older single-file, bundle, migration and host-test paths they use. Fixes, regression tests and the benchmark are at `424a002ac55c83ab69cd2f1fda3b41d5d020e591`. This is a post-release audit, **not** a new product version or a qualification of v0.4. The v0.3.0 candidate and its original results remain below.

- **Authoring inputs:** project reads pin and check file type before opening for data; searchable directories need not be listable. Build and emitted patch outputs now refuse aliases of their inputs before writing or submitting. Legitimate rebuilds to independent outputs still work. Member errors are not hidden by a missing host on `run`. The lexer shares a member path across its spans rather than copying the entire path per token; byte and Unicode positions remain member-relative.
- **Artifacts and migrations:** full output devices are `E_IO`, not successful empty artifacts; an intentional pipe close retains the old contract. Text fixes for another file name that file. Migration scaffolds for retargeted nested handles request the conversion actually needed; `diff` avoids a redundant finalization. Standalone's stale-base check is a **content hash**, not a generation counter; managed updates bind both commit and hash.
- **Live evidence:** the harness checks the executable actually running, checks JSON booleans without treating numbers as equal, and observes the managed log effect after approval. Cleanup no longer signals a PID solely because a sidecar names it. The standalone example now actually starts from `.zornproj`; the managed instructions compare the offline base with the saved source reply before verification/submission.

| Checks on the corrected paths | Observed result |
|---|---|
| Focused Cargo targets (`--locked`) | **270 passed:** `zorn-syntax` lib/project/roundtrip/robustness 38; `zorn-check` lib/diff/patch_checks/structure/unit_checks 44; `zorn-cli` lib/cli/project_cli/project_diff/store/managed_build 114; `zorn-codegen-c` lib/codegen/migrate_codegen/descriptor 58; `zorn-ir` pipeline/manifest 16. |
| `make test-projects` and `./tests/e2e/run.sh`, each on stock and ASan/UBSan hosts | **9/9 project observations and 8/8 standalone suites in each profile**, no skips. Same 3,103 packed bytes, `ir_hash 6cfe4fec…`, six byte-identical bundle artifacts, `bundle_hash 2b9f4eeb…`; matching live trap sites, wrapped-queue resize and restart. Malformed member: the exact identifier at `21:73` / bytes `791..803`, after a multibyte character on the same line. |
| `make test-managed`, then `ZORN_HOST=runtime/build/asan/zorn-host make test-managed` | **214/214 in each profile**, no skips. The restricted launcher refused before startup (`NoNewPrivs: 1`); the passing runs used the normal unprivileged user session with the existing subordinate-ID mapping, not a single-UID fallback. The managed demo also reached `Demo complete`, operator UID 1000 / agent UID 100000. |
| Standalone `ZORN_TEST_RPC_ONLY=foreign_uid` in the mapped user namespace | `rpc: foreign_uid ok`, without a skip, for the production and ASan/UBSan hosts. |
| Frozen single-file compatibility and the published walkthrough | Built the v0.2 CLI **and host** from `e1f416b64a7ffb0eb7c819426c62b0974a8b72ab`: `tests/projects/work_queue/oracle.py` passed with those executables, including both pinned hashes and live FIFO behavior. The v0.3 runbook's standalone shell blocks, including the reference edit, passed with twelve successful `jq` checks. |
| `python3 -B tests/verification/check_evidence.py` | 576 references, 0 unresolved; 99 planned keys, 0 mismatches. |

### Local project authoring cost

[`bench/project_authoring.py`](../../bench/project_authoring.py), release CLI, Intel Core Ultra 7 255H, x86-64 Linux 7.2.15/glibc 2.44, GCC 16.2.1, Rust 1.100.1, Python 3.14.8. Each row is 21 fresh processes after one warm-up, warm files, rotating case order. Time is end-to-end through receipt of stdout. Every result was checked against the independent seed or documented edit; `build` really invokes the native toolchain. [Reproduction](../../bench/README.md#parts).

| Command on the FIFO | Median (ms) | p95 (ms) |
|---|---:|---:|
| `check` one file | 1.69 | 1.94 |
| `check` three-member project | 1.64 | 2.11 |
| `pack` project | 1.45 | 1.79 |
| `diff` single-file base → edited project | 3.83 | 4.12 |
| `build` project | 78.17 | 79.71 |

The two `check` medians differ by less than their run-to-run spread. Native build is the costly operation on this small program; neither a speed advantage for projects nor a benefit from a particular backend follows. These are **not** managed commit latencies, cold-cache measurements or release thresholds. The next assignment addresses the observed five-edit capacity change: [fixed-array extents, §10.3](../../DESIGN.md#103-v04-fixed-array-extents).

## v0.3.0 release — qualified

**Decision: v0.3.0 is release-qualified on the x86-64 Linux/glibc profile below, for the one-cell multi-file authoring contract of [`DESIGN.md` §10.1](../../DESIGN.md#101-v03-reproducible-multi-file-programs) only.** Every check ran on candidate `fa021db2da866c12898079836ba100ee7e507989` in a clean linked worktree. The later commit that adds this record changes only documentation. Product version 0.3.0 (`compiler/Cargo.toml`, set on the candidate before testing); runtime ABI remains 1; managed wire remains 2. No new target, latency or language claim.

**Prerequisites.** All 7 predecessors of this decision are `done`, and every integration commit named in their closing notes is an ancestor of the candidate: project reader `4b95a82` (tk-32da62), composition `98217b7` (tk-d2c6db), FIFO oracle `4f96a58` (tk-9a6034), project CLI `91e75e5` (tk-6e1188), offline `diff` `e628cdb` (tk-c04512), standalone proof `589ff03`/`fb21b83` (tk-db3d4f), two-UID proof `bf7a4b3`/`3d425a3` (tk-d25122). Release base: `main` at `54f56fb2cce4`.

**Platform.** Unchanged from v0.2.0: Linux 7.2.15 x86-64, Intel Core Ultra 7 255H (16 logical CPUs), glibc 2.44, GCC 16.2.1, Clang 23.1.3, Rust/Cargo 1.100.1, Python 3.14.8, bubblewrap 0.13.1, util-linux 2.42.4. **Principals:** operator UID 1000, agent UID 100000 (first subordinate UID, logged by the launcher), mapped through the setcap `newuidmap`/`newgidmap` helpers from a session with `NoNewPrivs: 0`.

| Check on the candidate | Observed result |
|---|---|
| `make test-projects` (default production host) | 9 of 9 `PASS` lines, no skip: `oracle_hashes` (`pack` of `examples/work-queue/queue.zornproj` equals `tests/projects/work_queue/expected.zorn`, 3,103 bytes, `ir_hash 6cfe4fec…`); `artifact_parity` (canonical IR, hashes, generated C, source, the six bundle files and `bundle_hash 2b9f4eeb…` equal for project and single file); `entry_parity` (FIFO order, capacity boundary, full rejection, drain); `live_edit` (member edit applied in the same process, gen 1 → 2, queued jobs kept, stale base refused); `trap_site` (canonical-source site, identical for both); `migration_restart` (capacity 4 → 8 with `--migrate`, then checkpoint, `kill -9`, `--restore`: queue `[0, 4, 5, 6, 8, 9, 10, 11]`); `stale_base`; `malformed_member` (`E_UNKNOWN_NAME` at `queue/operations.zorn:25:38`, bytes 863..875, no packed text, cell untouched); inputs unchanged. |
| `ZORN_HOST=runtime/build/asan/zorn-host make test-projects` | Same 9 of 9 with the ASan/UBSan host. |
| `make test-managed` (default production host) | `ok: true`, **211 checks passed**, 0 skipped. Adds the project scenario to the v0.2 gate: the operator packs and bootstraps the oracle, the agent edits members in its own workspace and derives patches offline from one saved `source` reply, stale pairs (including after a same-hash repair) are refused, a capability is denied and then approved exactly, a manifest or path sent as patch text is refused, and the result survives reopen. |
| `ZORN_HOST=runtime/build/asan/zorn-host make test-managed` | `ok: true`, **211 checks passed**, 0 skipped. |
| `examples/managed-counter/run.sh` | Exit 0, `Demo complete`; operator host UID 1000, agent host UID 100000. |
| `make test` | 410 Cargo tests passed, 0 failed, 0 ignored, no `skipped:` note; standalone E2E `8 passed, 0 failed, 0 skipped` (`apply`, `conformance`, `counter`, `live_sim`, `projects`, `proofs`, `repl`, `store`). |
| `make asan` | Passed; sanitizer host profile qualified; standalone E2E with that host 8/8, 0 skipped. |
| `make -C runtime check-compilers` | Passed; GCC and Clang production host profiles qualified. |
| Standalone foreign-UID case | `rpc: foreign_uid ok` without a `SKIP` line for `build`, `build/asan`, `build/gcc` and `build/clang`, run in the user namespace shown in the [v0.2.0 record](#v020-release--qualified). |
| `python3 tests/model/managed_control.py` | 240,078 / 7,208 / 21,735 states (all / repair / grant); 9 of 9 mutants caught; 11 replay traces match. Bounded model, unchanged by v0.3. |
| `python3 tests/verification/check_evidence.py` | 576 references checked, 0 unresolved; 99 planned keys, 0 mismatches; 139 `E_`, 4 `W_`, 15 `TRAP_` names, none without a test mention. |

The normal run (`make test`, `make test-projects`, `make test-managed`) and the sanitized run (`make asan` and both `ZORN_HOST=runtime/build/asan/zorn-host` gates) are recorded separately above. No timings were taken for this release, and none of the v0.2 figures are reused as v0.3 evidence.

### Limits of the v0.3.0 qualification

- **One cell, one namespace.** A project is an ordered list of members that composes into one program. There are no modules, imports, separate compilation or packages. Repartitioning preserves identity only while declaration and attached-comment order is unchanged.
- **No snapshot of a workspace.** Members are read once per invocation, but another process editing several files at the same time can produce a mix (§10.1).
- **Artifact identity on one target and profile.** Equal generated C and `bundle_hash` were shown for one toolchain on one machine. No claim about identical native binaries across compilers.
- **Unchanged managed boundary.** `pack` and `diff` are local tools. The supervisor still receives only patch text and a saved `(commit_id, ir_hash)` pair; local verification grants nothing. The §7.8 fault-injection, hardware, sandboxing and standalone limits of the [v0.2.0 record](#limits-of-this-qualification) still apply.

### Next question, from this evidence

The work queue's one logical change, capacity 4 → 8, took five code edits in three members (`[i64; 4]`, `queue_capacity()`, two invariants, the `init` repeat literal; `CAPACITY_EDIT` in `tests/e2e/projects/projects.py`). Its migration repeats the old length as `% 4usize`, because neither the array type nor the old state exposes its length. The language has no named compile-time constant usable in an array length or invariant. The next language decision should therefore ask whether such a constant, or an array-length expression, can be admitted under §2.3 without changing hashing, layout or migration semantics. The FIFO carries `i64` jobs through `Option`, so it gives no evidence for data-carrying variants. No new build measurements were taken, so the [§10.2](../../DESIGN.md#102-choosing-what-follows) backend question stays open. This is a question, not a scheduled 0.4.

## v0.2 post-release audit

The audit covered the integrated range `7396601..9897d03` (43 commits including merges). The corrected code and regression tests are at `e1f416b64a7ffb0eb7c819426c62b0974a8b72ab`. This record is separate from the original v0.2.0 qualification below; it does not change the product version or the supported platform.

| Checks on the corrected code | Result |
|---|---|
| `make test-managed`, default production host | 174 checks passed, none skipped. Real operator UID 1000, agent UID 100000; no single-UID fallback. |
| `ZORN_HOST=runtime/build/asan/zorn-host make test-managed` | 174 checks passed with the ASan/UBSan production host, none skipped. |
| `examples/managed-counter/run.sh` | `Demo complete` with the two distinct UIDs. The restricted runner separately refused before startup with `NoNewPrivs: 1`; it did not count as a gate pass. |
| Focused Cargo tests, `--locked` | `zorn-cli` library, CLI and nine managed integration targets: 127 passed. `zorn-syntax` library, roundtrip and robustness: 23; `zorn-ir` pipeline and manifest: 16; `zorn-check` platform: 5. |
| Native RPC `control_fd_invalid`, `control_fd`, `control_fd_inflight`, `wire` | All four passed with each qualified host: GCC, GCC with ASan/UBSan, and Clang. |
| Standalone v1 E2E paths | `conformance`, `counter`, `store`, `apply` passed. |
| Bounded receipt/restart model and evidence index | All 9 mutants detected, 11 replay traces matched; 576 references checked, 0 unresolved. |

New regression cases distinguish an unconfirmed dispatch from a pre-dispatch refusal, reject a stale or same-height forked host journal, preserve an active daemon's scratch and the caller's workspace, and keep source text retrievable across the ABI. See [DESIGN.md amendments A48–A49](../../DESIGN.md#11-amendment-log-revision-2). No new latency measurements, physical power-cut tests, or other target qualifications are claimed.

## v0.2.0 release — qualified

**Decision: v0.2.0 is release-qualified on the x86-64 Linux/glibc profile below, for the managed single-cell contract of [`DESIGN.md` §8.5.1](../../DESIGN.md#851-managed-single-cell-updates-v02-release-contract) only.** Every check ran on tree `38f1c570903e78693f7f518a29be06069065c80f` in a clean linked worktree; its code is identical to candidate `75442a2d7ce569b330b258cbf5ca4236855b40e2` (the later commits change only this file and add the raw timing file). Product version 0.2.0 (`compiler/Cargo.toml`); runtime ABI remains 1; no language, IR, checkpoint or standalone RPC v1 change.

**Prerequisites.** All 13 v0.2 S0–S6 tickets are `done`, and every integration commit named in their closing notes is an ancestor of the tested tree. Release base: `main` at `458ebba6d117`.

**Platform.** Linux 7.2.15 x86-64, Intel Core Ultra 7 255H (16 logical CPUs), glibc 2.44, GCC 16.2.1, Clang 23.1.3, Rust/Cargo 1.100.1, Python 3.14.8, bubblewrap 0.13.1, util-linux 2.42.4. **Principals:** operator UID 1000, agent UID 100000 (the operator's first subordinate UID), mapped with the setcap `newuidmap`/`newgidmap` helpers. The worker process had `NoNewPrivs: 0`, which the mapping helpers require. The earlier attempt was blocked only because its runner set `NoNewPrivs: 1`.

| Check on that tree | Observed result |
|---|---|
| `make test-managed` (default production host `runtime/build/zorn-host`) | `ok: true`, **169 checks passed**, 0 skipped (the gate counts nothing as skipped). Covers read → verify → live migration, deny and scoped approval, refused native/operator access, competing and same-hash updates, closed connection after a committed repair, injected failures before and after each journal sync on both sides, restart and crash-loop recovery. Each check inspects state, durable generation, grants and receipts. |
| `ZORN_HOST=runtime/build/asan/zorn-host make test-managed` (ASan/UBSan host built as in [the gate README](../e2e/managed/README.md)) | `ok: true`, **169 checks passed**, 0 skipped. |
| `examples/managed-counter/run.sh` (operator demo, debug binaries) | Exit 0, `Demo complete`. |
| `make test` (legacy trusted mode included) | 362 Cargo tests passed, 0 failed, 0 ignored; standalone E2E 7 passed, 0 failed, 0 skipped. |
| `make asan` | Passed; sanitizer host profile qualified; standalone E2E with the sanitizer host 7/7, 0 skipped. |
| `make -C runtime check-compilers` | Passed; GCC and Clang production host profiles qualified. |
| Standalone foreign-UID case, all four host builds | The non-root runtime suites skip it. It passed without a skip for `build`, `build/asan`, `build/gcc` and `build/clang` in a user namespace that maps root to UID 1000 and the test's guest UID to a real subordinate kernel UID: `unshare --user --map-users=0:1000:1 --map-users=1:100000:65536 --map-groups=0:1000:1 --map-groups=1:100000:65536 env ZORN_BUILD_DIR=… ZORN_HOST=…/zorn-host ZORN_HOST_QUALIFIED=1 ZORN_TEST_RPC_ONLY=foreign_uid …/tests/test_rpc`. |
| `python3 tests/model/managed_control.py` | 240,078 / 7,208 / 21,735 states (all / repair / grant configurations); 9 of 9 injected mutants caught; 11 replay traces match. A bounded model, not a proof. |
| `python3 tests/verification/check_evidence.py` | 576 references checked, 0 unresolved; 99 planned keys, 0 mismatches; every `E_`/`W_`/`TRAP_` name has a test mention. |

### Cold managed patch latency

[Raw samples](../../bench/v0.2-managed-latency.json) from the [driver](../../bench/managed_latency.py), run after all builds and tests on the same tree, with no competing builds or test suites:

```sh
cargo build --manifest-path compiler/Cargo.toml --release --locked --workspace --features zorn-cli/bench-managed
ZORN_BIN_DIR="$PWD/compiler/target/release" examples/managed-counter/run.sh --bench-managed
```

The `bench-managed` feature only adds two timing lines to the supervisor's log. Default builds, which the gates above used, contain no timing code. Each of the 21 samples starts a fresh store, daemon and host from the same seed, patch, base (`f797eb4e…`) and nonce. The arena holds 32,768 × 32 bytes (1 MiB occupied payload, not counting arena metadata). No bundle or receipt is reused. The OS page cache was not flushed, so compiler and toolchain files were warm. Not CPU-pinned; one-minute load was 2.16 before and 1.98 after the run, and a desktop speech-recognition process was using about 1.8 of the 16 CPUs.

| Interval (clock and endpoints) | min | median | p95 (nearest rank) | max |
|---|---:|---:|---:|---:|
| Compiler job: supervisor monotonic clock around the confined verify + build job through bundle publication | 94.75 ms | 103.09 ms | 112.09 ms | 132.33 ms |
| Host submit → commit: supervisor monotonic clock around the private `host.patch` request through its commit reply | 5.29 ms | 6.33 ms | 12.44 ms | 15.99 ms |
| Agent round trip: launcher monotonic clock around one `zorn managed submit` invocation through the decoded receipt (process start-up and ledger syncs included) | 103.28 ms | 117.13 ms | 127.94 ms | 141.58 ms |

All 21 samples committed generation 2. After the commit and again after a daemon restart, each sample checked the live source, the receipt, `marker == 73` and the last arena element. These correctness checks are gates; the timings are not. Compare with the [v0.1 baseline](#integrated-v01-handoff-to-v02) (1 MiB: 0.979 ms code-only host submit → commit, 90.17 ms including compilation) only as a reference, because the endpoints differ. The managed interval is the first patch of a freshly started, store-backed host, reached over the supervisor's private stream. It includes the managed profile's one probation tick and the host's synced journal commit. The v0.1 figures come from the standalone benchmark harness described in that section. The managed host median is above the v0.1 5 ms host goal. **This makes no new latency claim and no sub-15 ms build claim.**

### Limits of this qualification

- **§7.8 fault injection, not hardware.** Journal sync cuts, daemon kills and process restarts are injected by the tests. The managed fixture store is a tmpfs that survives process restarts, not unmount, reboot or power loss. No physical power-cut experiment was run.
- **Hardware and platform.** One machine, x86-64 Linux/glibc only. No other architecture, libc, desktop OS or container runtime is qualified.
- **Sandboxing.** The build job runs in bubblewrap with the §8.5.1 limits. This is not a general native-code sandbox. The system compiler is trusted, and a process with the operator's OS permissions is outside the threat model.
- **Standalone v0.1** remains the trusted operator's interface, qualified here by `make test`/`make asan`. It is not a fallback for agents and not part of the managed security boundary.

### Operator handoff

1. Use the qualified profile above: x86-64 Linux/glibc, user and mount namespaces, a subordinate UID/GID range for the operator account, setcap `newuidmap`/`newgidmap`, bubblewrap, util-linux ≥ 2.39 (colon-separated ID maps), and a home directory that other users cannot read. Launch from a session with `NoNewPrivs: 0`. See [prerequisites](../../examples/managed-counter/README.md#prerequisites).
2. Before deploying, run both `make test-managed` profiles and `examples/managed-counter/run.sh` on the target machine. Any failure or preflight stop means that machine is not qualified. There is no single-UID or standalone fallback.
3. Run one `zornd` per cell and store. Give the agent only its end of a connected stream (`--agent-fd`), never `operator.sock`, the store, a standalone socket or runtime directory. Start with `--initial` only on an empty store. Grants default to empty.
4. Put the store on durable storage with a filesystem quota, in an operator-owned `0700` directory. Keep the runtime directory short (`operator.sock` within 108 bytes) and `0700`. Follow the [operator runbook](../../examples/managed-counter/README.md#operator-runbook) for review, approve/deny, checkpoint, resume, restart, fresh channels and the service-limit table.
5. Approve only a reviewed proposal. An approval covers exactly one proposal ID (cell, base, source bytes, nonce). After a lost reply, look up the receipt by ID on a fresh channel; never resubmit with a new nonce.

## Historical v0.1 audit

This directory holds the v0.1 release audit. It records which test exercises each requirement of
[`DESIGN.md`](../../DESIGN.md); it adds no tests of its own.

| File | Content |
|---|---|
| [`coverage.md`](coverage.md) | The planned inventory (one row per testable behavior, with its oracle), followed by [Audit evidence](coverage.md#audit-evidence): the named tests per row, their status and the gap tickets. |
| [`check_evidence.py`](check_evidence.py) | Checks that every test cited in the evidence section exists (Rust `fn`, C function, Python `def`, e2e script or case, corpus fixture), that every planned case key has exactly one evidence row, that the status line at the top of `coverage.md` matches the rows, and that every `E_`, `W_` and `TRAP_` name of DESIGN.md appears in a test source. It prints the rows per status. |

Language rules are delegated to the [conformance corpus](../conformance/README.md); its
fixtures count through the tests that consume them (`zorn-syntax/tests/conformance.rs`,
`zorn-check/tests/conformance.rs`, `zorn-check/tests/patch_checks.rs`,
`zorn-codegen-c/tests/conformance.rs` and `tests/e2e/conformance/`).

## Re-running the audit

1. Start from a clean checkout and build nothing in advance.
2. Run the suites in this order, keeping each log:
   ```sh
   make -C runtime test asan check-compilers
   (cd compiler && cargo test --workspace --locked --no-fail-fast -- --show-output)
   make test
   make asan
   ./bench/run.sh --json     # full workloads; keep stdout for measurements, stderr for progress
   ```
   Build the runtime first: on a checkout where it has not been built, the live tests in
   `zorn-cli/tests/cli.rs` fail with `E_HOST_NOT_FOUND`, and without `--no-fail-fast` cargo stops
   at the first failing test binary (AGENTS.md gives the order).
3. Check that the logs show real executions, not skips:
   - each runtime build prints `production host profile: qualified` (otherwise the production
     host refuses cells, and the live CLI tests and e2e suites skip);
   - `tests/e2e/run.sh` ends with `e2e: 7 passed, 0 failed, 0 skipped` (an empty suite
     directory also exits 0, so check the count);
   - the Cargo log must contain `0 cases listed as UNSPECIFIED`, no ignored tests and no
     `skipped:` note. `--show-output` exposes early returns from otherwise passing live tests;
   - an unprivileged runtime run skips `foreign_uid`. To exercise that branch separately, run
     `ZORN_TEST_RPC_ONLY=foreign_uid ZORN_HOST_QUALIFIED=1 ZORN_BUILD_DIR="$PWD/build" build/tests/test_rpc`
     from `runtime/` as root **inside an isolated container**. Use the same qualified build,
     loader, libc and libm; a different build ID must be refused, not bypassed. Require
     `rpc: foreign_uid ok` **without** a `SKIP` line.
4. `python3 tests/verification/check_evidence.py` must exit 0: no unresolved reference, no key
   mismatch, no name without a test mention.
5. For each row whose cited tests changed, update the evidence table and the status line; when
   a missing variant is fixed, cite the assertion and run it before changing the status.

## Run record

### Integrated v0.1 handoff to v0.2

**Functional baseline: `b0ce866416457ebf64189d9eb254c33cc9fbfde3`, on the qualified x86-64 Linux/glibc host.** The previous candidate and the completed unsigned-add, snapshot-rollback and parallel compiler-test changes were not all on `main`. This run tested them together with the [new regression cases](coverage.md#integrated-handoff-regressions). No v0.2 features or design exceptions were added.

| Check on that tree | Observed result |
|---|---|
| `make -C runtime test`, `asan`, `check-compilers` | All four production host builds qualified: default `cc`, ASan/UBSan, GCC and Clang. Each ran 14 C binaries and 22 qualification checks. The non-root runs skipped the foreign-UID case; a separate network-isolated root container ran that case on the same production host without a skip. |
| `RUST_TEST_THREADS=3 cargo test --workspace --locked --no-fail-fast -- --show-output` in `compiler/` | 304 passed, 0 failed, 0 ignored; 30 test binaries and four doc-test groups. The annotated corpus listed zero `UNSPECIFIED` cases. |
| `tests/e2e/run.sh`, then with `ZORN_HOST` set to the sanitizer host | Both: 7 passed, 0 failed, 0 skipped. Includes live edits, migration, rollback, the debugger loop and store-backed restart. |
| `python3 tests/model/patch_queue.py`; `python3 -B -m unittest discover -s bench -p test_report.py` | Bounded two-writer/one-reader model: 4,202 states, 458 terminal histories, 35 result combinations. All 11 benchmark report tests passed. |

#### Benchmark without competing audit work

[Raw full run](../../bench/v0.1-release-audit.json), release CLI, 90 s, after all builds and tests. Steady-state and guard samples were pinned to CPU 5 of the Core Ultra 7 255H, on AC with `intel_pstate`, `powersave` and `performance` EPP. No other audit agents, tests or separate builds ran during measurement; this was not an OS-isolated CPU. One-minute system load was 3.71 just after the build and 1.87 at the end.

| Workload, checked time / C `-O2` (21 samples) | GCC 16.2.1 | Clang 23.1.3 |
|---|---:|---:|
| `arith` | 1.06× | 1.47× |
| `particles` | 0.86× | 1.38× |
| `calls` | **3.83×** | **1.80×** |
| `arrays` | 1.09× | 1.12× |
| `matrix` | 1.42× | 1.03× |

All ten workload/compiler results matched C. Only recursive `calls` missed 1.5×. The unchecked Clang `particles` control still took 1.23× C time, so removing checks does not generally make generated code as fast as hand-written C.

Unlike the previous battery run, the guard reference conditions were met. Nine batches of one million empty guarded calls per compiler gave median thread CPU costs of **59.92 ns (GCC) and 55.82 ns (Clang)**. Both missed 50 ns; maximum-clock projections do not change that result.

| State | Code-only host submit → commit, median | Total including compilation, median |
|---|---:|---:|
| 1 KiB | 0.458 ms | 87.62 ms |
| 1 MiB | 0.979 ms | 90.17 ms |
| 100 MiB | 50.929 ms | 141.72 ms |

Both scored host submissions met 5 ms. The worst additional pause among all scored cases was 1.187 ms against a 16 ms period. At 100 MiB the full-snapshot, zero-probation code patch added 70.69 ms in the worst sample; this size is outside both budgets. Timings are goals, not functional gates.

This qualifies neither untrusted native clients nor other architectures, arbitrary concurrency or real power-loss recovery. Store failure injection and restart are executable tests, not a physical power-cut experiment.

### Release candidate (`tk-f32a0c`)

**Decision: ready as the v0.1 functional baseline on the qualified host profile, at `5fbf9f393f4c8860aecc597be226c442853dc276` only.** Clean linked worktree, no prebuilt runtime or compiler. All 50 prerequisites are included; the replacement-state quota fix (`tk-254058`, original `e68cc15262`) was still on a topic branch and was integrated before the run. The two preliminary checkouts without all prerequisites were excluded.

Linux 7.2.15 x86-64, Intel Core Ultra 7 255H (16 logical CPUs), glibc 2.44, GCC 16.2.1, Clang 23.1.3, Rust/Cargo 1.100.1, Python 3.14.8, GNU Make 4.4.1.

| Command | Observed result and comparison with `aa37689` |
|---|---|
| `make -C runtime test asan check-compilers` | Passed. Four build directories qualified the production host: `cc` and GCC `6761441e9f2e`, ASan/UBSan `f42987976df5`, Clang `81f3ea768bab`. Each ran 14 C binaries (including portable ABI), 49 host cases, 39 store cases, 32 RPC cases with five queue replays, and 22 qualification checks (previously 16). Each skipped only foreign UID, independently covered below. |
| `ZORN_TEST_RPC_ONLY=foreign_uid ZORN_HOST_QUALIFIED=1 …/test_rpc` | Passed without skip in a network-isolated root container with the **same** qualified `cc` binary, loader, libc and libm mounted read-only and an executable private `/tmp`. Two other-UID connections were refused before sending a request; the same-UID ping still worked. |
| `cd compiler && cargo test --workspace --locked --no-fail-fast -- --show-output --test-threads=1` | 302 passed (previously 279), 0 failed, 0 ignored or filtered, no early live-test skip, 30 binaries and four doc-test runs. Zero `UNSPECIFIED` fixtures; native corpus ran with both compilers at `-O0` and `-O2` plus sanitizers. |
| `./tests/e2e/run.sh` and `ZORN_HOST="$PWD/runtime/build/asan/zorn-host" ./tests/e2e/run.sh` | Each: 7 passed, 0 failed, 0 skipped. The conformance suite covered all 97 run + 47 patch cases (previously 95 + 46) with each host. |
| `python3 tests/model/patch_queue.py` | Passed, unchanged counts: single writer 11/16 states without/with failures, two writers 258 states / 35 terminal histories, two writers and a reader 4,202 states / 458 terminal histories / 35 result combinations. |
| `python3 -B -m unittest discover -s bench -p test_report.py`; `BENCH_CPU=5 ./bench/run.sh --json` | Nine report tests passed. Full benchmark ran serially after the functional suites; all ten workload/compiler results matched the C references. Timing results below are not release gates. |

[Executable postconditions](coverage.md#release-candidate-postconditions) trace ownership through native execution and distinguish a refused publication, a failed probation rollback, a synced commit and an unknown outcome at the CLI. The reference checker verifies that cited tests and inventory rows exist; it does not exercise those postconditions.

**Limits.** This does not qualify other architectures, libc builds or instrumentation, prove arbitrary client counts, or reproduce an electrical power loss. Fault injection exercises the store in-process; the CLI observes scripted uncertain replies, not the same injected I/O failure passing through an external production host. Cargo was serial; it does not qualify parallel test-runner timing (see `tk-1872a1`).

#### Full benchmark

Checked / C `-O2` ratios (target ≤1.5×):

| Workload | GCC | Clang |
|---|---:|---:|
| arith | 1.08× | **1.76×** |
| particles | 0.86× | 1.35× |
| calls | **3.72×** | **1.81×** |
| arrays | 1.25× | 1.20× |
| matrix | 1.42× | 1.02× |

| State | Code-only submit median | Code-only total median / p95 | Migrating total median / p95 | Longest tick gap, full / none (zero probation) | Clone median | Checkpoint / restore medians |
|---|---:|---:|---:|---:|---:|---:|
| 1 KiB | 0.74 ms | 84.47 / 90.81 ms | 93.21 / 101.10 ms | 16.28 / 16.15 ms | 0.002 ms | 2.37 / 5.69 ms |
| 1 MiB | 0.77 ms | 88.43 / 95.43 ms | 101.11 / 104.39 ms | 16.47 / 16.11 ms | 0.474 ms | 9.62 / 10.39 ms |
| 100 MiB | 50.11 ms | 139.78 / 144.55 ms | 144.03 / 156.45 ms | 46.66 / 16.25 ms | 44.32 ms | 547.33 / 661.42 ms |

Both scored code-only submissions met 5 ms, and all scored pause cases stayed within budget. The 100 MiB numbers are observations outside those budgets. Median eval took 84.66 ms through the CLI and 0.059 ms in the host. Guard median thread CPU cost was 56.62 ns (GCC) and 53.19 ns (Clang). The selected reference core (CPU 5) was on battery (`ac_online=0`), so the guard's AC-reference 50 ns budget was **not scored**, rather than passed or failed.

### Previous audit (`tk-b23522`)

**2026-12-04, `aa37689` (tk-b23522).** Clean linked checkout, no prior build artifacts. The initial run at `3a55a4f` also passed; source inspection exposed gaps that passing suites could not detect. This record is the repeat after integrating the checker fix and the ABI, host and RPC regressions.

Linux 7.2.15 x86-64, Intel Core Ultra 7 255H (16 logical CPUs); GCC 16.2.1, Clang 23.1.3, rustc/Cargo 1.100.1, Python 3.14.8, GNU Make 4.4.1.

| Command | Result | Observed evidence |
|---|---|---|
| `make -C runtime test asan check-compilers` | pass (235 s) | All four production host profiles qualified. Each build ran 13 C test programs, the portable ABI variant, standalone header and include checks, manifest comparison and 16 qualification tests. Each ran all five model replays. Only the foreign-UID case skipped as non-root. |
| `ZORN_TEST_RPC_ONLY=foreign_uid … build/tests/test_rpc` | pass | Isolated root container, same qualified production host, loader, libc and libm: `rpc: foreign_uid ok`, no skip. Two foreign clients were refused; the same-UID ping still worked. |
| `cargo test --workspace --locked --no-fail-fast -- --show-output` in `compiler/` | pass (116 s) | 30 binaries and 4 doc-test runs; 279 passed, 0 failed, 0 ignored, no `skipped:` note. `annotated_corpus` reported `0 cases listed as UNSPECIFIED`. |
| `make test` | pass (221 s) | Runtime and compiler, E2E, bounded model and quick benchmark. E2E: **7 passed, 0 failed, 0 skipped**: `apply`, `conformance` (95 run + 46 patch cases), `counter`, `live_sim` (handle-preserving migration), `proofs` (including competing writers), `repl`, `store` (including restart and next handle). |
| `make asan` | pass (131 s) | ASan/UBSan runtime and all seven E2E suites against the qualified sanitizer host; 0 failed, 0 skipped in E2E. |
| `./bench/run.sh --json` | pass (137 s) | Full mode; all five workloads matched the C reference on both compilers. Timing budgets are measurements, not pass/fail gates. |

**Failure propagation.** The passing Cargo case `e2e_runner_with_zero_trivial_and_failing_suites` injects a failing child into the actual runner, checks `FAIL b-broken (exit 1)` and runner exit 1, and verifies cleanup. An empty suite directory returns 0; that result was not counted as discovery.

**Bounded model.** One writer: 11 reachable states without failures, 16 with failures. Two writers: 258 states / 35 terminal histories. Two writers and a reader: 4,202 states / 458 terminal histories / 35 result combinations. The separate serial oracle checks this finite model; all five named schedules also ran over real RPC. This is not a proof for arbitrary client counts.

### Normal benchmark

Ratios below compare checked code to C `-O2`; the steady-state budget is 1.5×. The latency driver used its release profile and the CLI its workspace debug build.

| Workload | GCC: checked / C | Clang: checked / C |
|---|---:|---:|
| arith | 1.07× | 1.72× |
| particles | 0.80× | 1.74× |
| calls | 3.79× | 1.81× |
| arrays | 1.22× | 1.20× |
| matrix | 1.30× | 1.00× |

Full patch latency, milliseconds (median / p95):

| Patch | State | Verify | Generate | C compile | Submit to commit | Total |
|---|---:|---:|---:|---:|---:|---:|
| code only | 1KiB | 0.85 / 1.05 | 1.85 / 2.14 | 103.25 / 110.51 | 0.32 / 0.71 | 106.24 / 113.79 |
| migrating | 1KiB | 0.95 / 1.14 | 1.93 / 2.07 | 122.91 / 126.10 | 0.61 / 0.93 | 126.61 / 130.65 |
| code only | 1MiB | 0.92 / 0.97 | 1.93 / 1.98 | 108.21 / 115.92 | 0.98 / 1.24 | 111.95 / 119.74 |
| migrating | 1MiB | 1.12 / 1.24 | 2.31 / 2.50 | 142.83 / 152.96 | 1.48 / 2.15 | 147.69 / 158.00 |
| code only | 100MiB | 0.95 / 1.10 | 2.07 / 2.31 | 127.89 / 135.88 | 20.21 / 22.39 | 151.82 / 161.39 |
| migrating | 100MiB | 1.35 / 1.48 | 2.72 / 3.17 | 166.49 / 181.81 | 27.59 / 30.53 | 198.75 / 216.85 |

| State | Longest tick gap, full / none (code only, no probation) | Median clone (bytes / ms) | Median checkpoint write / restore |
|---|---:|---:|---:|
| 1KiB | 16.11 / 16.14 ms | 1,216 / 0.003 | 1.70 / 4.42 ms |
| 1MiB | 16.16 / 16.21 ms | 1,179,712 / 0.628 | 10.77 / 13.56 ms |
| 100MiB | 26.57 / 16.34 ms | 150,995,008 / 14.627 | 863.22 / 764.76 ms |

The 1.5× steady-state budget was missed by `calls` on both compilers and by `arith` and `particles` on Clang. A code-only 100 MiB patch also exceeded the 5 ms submit-to-commit budget (20.21 ms median). These are measured misses, not missing coverage.

Guard cost (GCC / Clang): 203 / 201 cycles per call, equivalent to 39.9 / 39.4 ns at the 5.1 GHz maximum clock used for the 50 ns budget. At the observed clocks the measured costs were 78.7 / 71.8 ns. Median eval round trip: 105.58 ms through the CLI, 0.11 ms in the host.
