# Blind authoring check

Can an agent that knows nothing about Zorn write a working program with only the installed
toolchain? One fresh Claude Code session gets exactly this prompt and nothing else:

    i want a basic window but with sdl3 and sdl3-gpu in zorn

The harness records what the agent did. Afterwards it runs the program itself and checks whether
a real SDL3 GPU frame was presented.

By repository policy (AGENTS.md, "Tests that involve an agent") the agent is Claude Haiku 5.5
(`claude-haiku-5-5`) through Claude Code at effort `low`. There is no flag to choose another
model. **A Haiku failure is a finding about Zorn's environment (CLI, diagnostics, skill, docs)
and is filed as a bug**, never fixed by switching to a stronger model. Other harnesses may add
comparison rows but never replace this one.

This directory ships the check. A single run is a smoke test. Multi-run qualification is run by
the owner on `main`; it is not a ticket gate.

## Prerequisites

- Linux with `bwrap` (bubblewrap ≥ 0.8), `sway` (for the private headless display), `cc`,
  `make`, `git`, `pkg-config`, `readelf` and Python 3.
- SDL3 development headers and libraries (`/usr/include/SDL3/SDL_gpu.h`, `pkg-config sdl3`), and a
  GPU with a Vulkan driver (the display test below finds out whether frames can be presented).
- A logged-in Claude Code (`claude` on `PATH`). The harness uses the account's
  `.credentials.json` (from `CLAUDE_CONFIG_DIR`, the Omarchy account home, or `~/.claude`), or
  `ANTHROPIC_API_KEY`.
- To build from a checkout: what `make install-build` needs (Rust, Cargo, a C17 compiler).

## Command

    sh tests/agent/blind-authoring/run.sh                       # install this checkout, run once
    sh tests/agent/blind-authoring/run.sh --checkout DIR        # install another checkout
    sh tests/agent/blind-authoring/run.sh --prefix DIR          # use an existing install
    sh tests/agent/blind-authoring/run.sh --preflight-only      # verify isolation, no agent

Options: `--out DIR` (record directory; default a new `$TMPDIR/zorn-blind-out-*`),
`--timeout-min N` (session limit, default 30), `--display headless|host|none` (see below),
`--keep` (keep the scratch directory; credentials are always deleted), `--record-copy FILE`
(also write the record there), `--reanalyze OUT` (recompute the session fields of an existing
record directory from its kept transcript after an analyzer change; the run itself and the frame
observation stay), `--harness claude-code` (the default and the reported row).
`--harness omp` is reserved for an optional Oh My Pi comparison row. It is not implemented yet:
omp keeps its credentials in `agent.db` together with its session history, so it first needs an
isolated profile that holds only a provider key.

`--checkout` runs `make -C DIR install-build` and then
`make -C DIR install PREFIX=<scratch>/prefix`. The exit status is 0 when a record was written,
2 for a harness error, and 3 when the isolation preflight failed (in that case the agent is not
started).

Unit tests for the analyzer, the `zorn` shim and the preflight checks:

    python3 -IB -m unittest discover -s tests/agent/blind-authoring -p 'test_*.py'

## Isolation model

The agent runs in a bubblewrap sandbox:

- The root file system is read-only. That is how the system C compiler, the SDL3 headers and
  libraries, Python and the `claude` binary stay visible.
- `/home`, `/tmp`, `/var/tmp`, `/run`, `/mnt`, `/media` and `/srv` are fresh, empty tmpfs mounts.
  The operator's home path then holds only three things:
  - `~/work`: an empty work directory, the only persistent writable place.
  - `~/.local`: the files of the Zorn install, read-only, as if installed with the default
    `PREFIX=~/.local`.
  - `~/.claude`: a fresh Claude config (`CLAUDE_CONFIG_DIR`). It holds only the OAuth entry of the
    credentials file and `skills/zorn`, a link to the installed skill, just as
    `make install SKILLS_DIR=~/.claude/skills` would make. It has no transcripts, memory,
    `CLAUDE.md`, settings, plugins or other skills of the operator. Claude Code's built-in skills
    remain; the record lists them from the session's init event.
- PID, IPC, UTS and user namespaces are private, and nested user namespaces are disabled. The
  environment is cleared and rebuilt.
- `claude -p '<prompt>' --model claude-haiku-5-5 --effort low --output-format stream-json
  --verbose --no-session-persistence --setting-sources user,project,local --strict-mcp-config
  --permission-mode dontAsk --allowedTools Bash,Read,Write,Edit,Glob,Grep,Skill
  --disallowedTools WebFetch,WebSearch,Bash(curl:*),Bash(wget:*)`. This is one turn with no
  extra system prompt and no follow-up.
- A logging `zorn` wrapper comes first on `PATH`. It records each invocation (argv, cwd,
  monotonic and wall times, exit status, duration and the first diagnostic codes, but never the
  output) on a FIFO. The harness reads that FIFO outside the sandbox.
- Display: by default a private headless sway (wlroots headless backend with the GLES renderer
  on the local GPU, Xwayland disabled). Only its Wayland socket is shown to the sandbox, never its
  IPC socket, because `swaymsg exec` would run commands outside the sandbox. Xvfb does not work
  here: Mesa's Vulkan driver needs DRI3 to present, and Xvfb has none, so `SDL_CreateGPUDevice`
  fails. With `--display host` the sandbox gets the operator's own `WAYLAND_DISPLAY`, and windows
  appear on the desktop. `--display none` gives no display, and no frame can be observed.

Before the agent starts, a preflight runs in the same sandbox. It fails closed and checks that:

- the checkout, every path in `git worktree list`, `.tickets`, `tests/fixtures`, this directory,
  the scratch and record directories, and the operator's `~/.claude.json`, `CLAUDE.md`,
  settings, transcripts, `~/.ssh`, `~/.config` and `~/.omp` are not visible;
- `/home`, the home, the work directory, the config and `/tmp` contain only the expected entries;
- `/opt`, `/usr/local`, `/srv`, `/mnt`, `/media`, `/tmp` and `/var/tmp` contain no files named
  `*zorn*`;
- `zorn`, the skill's `SKILL.md`, `/usr/include/SDL3/SDL_gpu.h` and the Wayland socket are
  visible;
- `zorn --json help` succeeds through the shim, and the shim's log reaches the harness.

Limits:

- The network is shared, because the model API needs it. Web tools and `curl`/`wget` are denied
  by permission rules, but other programs (`python3`, `git`) could still reach the network, and so
  could abstract Unix sockets (for example a desktop X server, if the agent guessed `DISPLAY`).
- The agent can read its own OAuth token in `~/.claude/.credentials.json`, because Claude Code
  itself needs it. If the session refreshes the token, the harness writes the rotated entry back
  to the operator's credentials file (only if that file did not change meanwhile), so the
  operator's login keeps working.
- The shim logs `zorn` calls made by name. A call to `~/.local/bin/zorn` by absolute path
  bypasses it; the record flags such commands under `shim_bypass_suspected`. A process in the
  sandbox can write forged lines to the FIFO, but it cannot remove lines already logged.
- The root file system is visible, so any Zorn material outside the scanned roots (for example
  under `/usr/share`) would leak. The preflight scans only the usual places.

## Frame observation (by the harness, not the agent)

After the session the harness copies the work directory and picks a target in this order:

1. the agent's last `zorn run` target;
2. the target of its last successful `zorn check`;
3. the only (or shallowest) `.zornproj`;
4. the only (or shallowest) `.zorn` file.

It runs the target in a sandbox without network on the same display for 10 seconds:
`zorn --json run TARGET --allow-native`, plus the agent's own `run` flags. If the run is refused
with `E_CAP_NOT_GRANTED`, it retries once with the missing grants.

`frame_probe.c` is built as a wrapper library named `libSDL3.so.0` and put in front of the real
library through `LD_LIBRARY_PATH`. Its only dependency is the real SDL3, by absolute path, and
it carries SDL3's symbol version. It logs `SDL_CreateGPUDevice`, `SDL_ClaimWindowForGPUDevice`,
`SDL_(WaitAnd)AcquireGPUSwapchainTexture` and `SDL_SubmitGPUCommandBuffer(AndAcquireFence)` and
forwards every call unchanged. It is not an `LD_PRELOAD` object because zorn-host refuses to start
when an unqualified object is loaded at admission. SDL3 itself is loaded later, so the wrapper is
loaded later too. A frame counts only when one process acquired a non-NULL swapchain texture and
a later submit succeeded.

Two self-tests run on the same display, so that a null result is never a probe bug:

- `probe_ref.c`, a C program built by the harness, shows whether this display can present SDL3
  GPU frames at all.
- `reference/window.zornproj`, a header-backed Zorn binding with no hand-written C, shows that the
  probe reaches a program started by this toolchain's `zorn run`. A toolchain without
  header-backed bindings fails this self-test.

Neither self-test is ever visible to the agent.

`frame.observed` is:

- `true` only for a frame the probe saw;
- `false` when the program loaded SDL3 and presented nothing, failed to build or run, or no
  target exists;
- `null` when the display cannot present frames (the C reference failed), or when the probe was
  never reached (the program never loaded `libSDL3.so.0` through the library search path).

## Record format

`OUT/record.json` (schema `zorn-blind-authoring/1`):

| Key | Contents |
|---|---|
| `toolchain` | `revision` and `dirty` (tracked changes) of the checkout, or the `--prefix`; `zorn_sha256` and the hashes of the installed files; the subcommands of `zorn --json help`, `help_version` and `has_doc_command` |
| `harness` | launcher, Claude Code version, model, effort, tool allow and deny lists, setting sources, permission mode, timeout, auth kind, argv (prompt redacted; it is in `prompt`) |
| `isolation` | bwrap version, display, preflight result and failures, the session's init event (tools, skills, plugins, MCP servers), `skill_loaded`, `credentials_refreshed` |
| `session` | exit code, `timed_out`, `wall_time_s`, `tool_calls` and counts, every `shell_commands` entry verbatim, `files_read`, `files_written`, `searches`, `docs_consulted` (`zorn doc/help/explain` calls, Skill tool uses, `SKILL.md` reads, SDL headers read), `zorn_invocations` (argv, exit, times since session start, diagnostic codes), `time_to_first_successful_check_s`, `syntax_corrections` (failed `check`/`build`/`run` before the first successful check, with their first error codes), `authored_files` (path, size, sha256, kind), `hand_written_c` and the files involved, `shim_bypass_suspected`, `permission_denials`, `final` (result subtype, turns, cost, usage, final text truncated to 2000 characters) |
| `frame` | `observed`, `reason`, target and how it was chosen, and the probe summaries of the C reference, the Zorn reference and the authored run |
| `outcome` | `first_successful_check`, `frame_observed`, `hand_written_c`, `success` (a frame observed without hand-written C; `null` when the frame could not be judged) |

The full transcript (`transcript.jsonl`, with receive times in `transcript.times`), the shim log
(`zorn-calls.jsonl`), the preflight report, probe logs, `sway.log` and a copy of the authored
files stay in `OUT/`. They are never committed. `records/` holds only `record.json` files of
reference runs, named `<date>-<revision>-<harness>.json`.

## Comparing an old and a new toolchain

Run the same isolation twice and compare the two records, for example:

    sh tests/agent/blind-authoring/run.sh --checkout ~/old-checkout --out /tmp/blind-old
    sh tests/agent/blind-authoring/run.sh --checkout ~/new-checkout --out /tmp/blind-new

or use `--prefix` with two existing installs. Everything except the toolchain stays fixed: the
prompt, model, effort, flags, sandbox and probe. Compare `outcome`,
`time_to_first_successful_check_s`, `syntax_corrections.count`, `docs_consulted` and `tool_calls`.
Model output varies from run to run, so an improvement needs several runs on each side. A single
earlier run, and especially a non-blind one, proves nothing.

## Recorded runs

Both runs used the same harness, prompt, model, effort, sandbox and probe; only the toolchain differs.

| Record | Toolchain | Outcome | First successful check | Session | Tool calls | Failed checks before it | Lookups |
|---|---|---|---|---|---|---|---|
| `2026-12-09-bdcb3a9-claude-code.json` | `bdcb3a9`, no `zorn doc` | 609 frames, no C | 42.7 s | 278 s | 43 | 11 | `zorn help`, `SKILL.md` |
| `2026-12-09-6f6790f-claude-code.json` | `6f6790f`, with `zorn doc` | 606 frames, no C | 45.4 s | 56 s | 5 | 0 | skill, `zorn doc`, `zorn doc sdl`, `zorn doc native` |

One run per toolchain suggests a difference; it does not measure one (see above).
