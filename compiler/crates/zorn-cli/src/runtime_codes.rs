//! Runtime error codes (DESIGN.md §7, §8.2, §8.4) and trap names (§4.8), as served by `zorn explain`.
//!
//! The compiler crates publish their own diagnostic tables (`DIAG_CODES`); codes that appear
//! there (for example `E_PATCH_STALE_BASE`, `E_TARGET_UNSUPPORTED`, `E_INTERNAL`) are not
//! repeated here, so `explain` has exactly one entry per code.

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum RuntimeKind {
    Error,
    Trap,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub struct RuntimeCode {
    /// The code, e.g. `E_CELL_BUSY` or `TRAP_INT_OVERFLOW`.
    pub code: &'static str,
    pub kind: RuntimeKind,
    /// Short title.
    pub title: &'static str,
    /// What it means, which methods or commands produce it, and the process state afterwards.
    pub explanation: &'static str,
    /// A minimal situation or command that produces it.
    pub example: &'static str,
    /// The typical fix an agent can apply in one step.
    pub remedy: &'static str,
}

const fn error(
    code: &'static str,
    title: &'static str,
    explanation: &'static str,
    example: &'static str,
    remedy: &'static str,
) -> RuntimeCode {
    RuntimeCode {
        code,
        kind: RuntimeKind::Error,
        title,
        explanation,
        example,
        remedy,
    }
}

const fn trap(
    code: &'static str,
    title: &'static str,
    explanation: &'static str,
    example: &'static str,
    remedy: &'static str,
) -> RuntimeCode {
    RuntimeCode {
        code,
        kind: RuntimeKind::Trap,
        title,
        explanation,
        example,
        remedy,
    }
}

/// What a trap does to the process, by the phase it was raised in (§4.8, §7.3–7.5, §8.2, §8.6).
macro_rules! trap_outcome {
    () => {
        " A trap abandons the current entry invocation and cannot be caught in the language. \
         What follows depends on the phase: in a steady-state step the cell is parked with its \
         state as the trap left it (§7.5; with `--on-fault exit` or `restore` the host exits or \
         restores instead); in `tick` it parks the cell and is returned as E_STEP_TRAP; during a \
         patch migration it rejects the patch (E_MIGRATION_TRAP) and during probation it rolls \
         the patch back (E_PROBATION_TRAP), leaving the previous generation running; in `eval` \
         it fails with E_EVAL_TRAP and in `exec` with E_EXEC_TRAP after restoring the snapshot; \
         in `init` start-up fails with E_INIT_FAILED. The fault record (trap name, function, \
         line, column, expression text) is in `details.fault` and in `inspect`."
    };
}

pub const RUNTIME_CODES: &[RuntimeCode] = &[
    error(
        "E_CALLBACK_BIND", "Native callback registration failed",
        "At startup the trusted adapter could not bind its required targets to this host.",
        "A binding names on_poll but the cell defines no compatible stateless callback target.",
        "Match the target name and scalar signature to a pure, import-free top-level function; start a fresh standalone host.",
    ),
    error(
        "E_CALLBACK_MISMATCH", "A live native callback would lose its target",
        "The candidate generation removed a bound function or changed its callable signature. It was not published.",
        "A native library still holds a fn()->i32 callback, but a patch changes its return type to i64.",
        "Keep the bound function's name and ABI and patch its body, or restart with a new binding.",
    ),
    // ---------------------------------------------------------------- every method (§8.2)
    error(
        "E_BAD_REQUEST",
        "Malformed request",
        "The host rejected the request line before running it: invalid JSON, a wrong protocol \
         version, a missing or mistyped parameter, a request over 1 MiB, or a parameter \
         combination the method forbids (for example a code-only `patch` with `snapshot: none` \
         and a positive `probation_ticks`). Any method can return it. Nothing was changed.",
        "zorn patch counter patch.zorn --snapshot none --probation-ticks 1",
        "Fix the named parameter (see `error.message`) and resend; for `snapshot: none` pass \
         `--probation-ticks 0`.",
    ),
    error(
        "E_UNKNOWN_METHOD",
        "Unknown RPC method",
        "The request named a method that is not in the host's method table (§8.2). Nothing was \
         changed. This usually means the CLI and `zorn-host` come from different versions.",
        "{\"v\":1,\"id\":\"1\",\"method\":\"reload\",\"params\":{}}",
        "Use one of the methods of §8.2, or rebuild the host and the CLI from the same checkout.",
    ),
    error(
        "E_CELL_BUSY",
        "Request not dispatched",
        "All methods except `ping` and `interrupt` run on the cell thread at an update point. \
         The cell did not reach one within the request timeout (`--request-timeout-ms`, default \
         5000, or the request's `timeout_ms`), typically because a step is running very long or \
         is stuck. In managed mode the supervisor can also be recovering or waiting for \
         another approval. E_CELL_BUSY guarantees this request made no change.",
        "zorn state counter   # while a step loops for a long time",
        "Run `zorn interrupt <target>` to stop the running entry (it parks the cell), or \
         retry with a larger timeout. In managed mode inspect service status and pending receipts.",
    ),
    error(
        "E_SHUTTING_DOWN",
        "Host is shutting down",
        "The host received `shutdown` (or SIGTERM/SIGINT) and answers every request still \
         queued with this code. The request was not executed; the process is exiting, after \
         writing its final checkpoint when a store is configured.",
        "zorn stop counter & zorn state counter",
        "Start the cell again with `zorn run` (with `--store` it resumes from the stored \
         generation) and resend the request.",
    ),
    error(
        "E_OOM",
        "Host allocation failed",
        "The host itself could not allocate memory while no cell code was running, for example \
         while cloning the state for a snapshot, restoring a checkpoint, or building a reply, \
         or a restore exceeded the domain quota (`--mem-limit`). Any method can return it. The \
         request failed and nothing changed; the live state is untouched. (Allocation failure \
         inside cell code is TRAP_OOM instead.)",
        "zorn patch counter patch.zorn   # host started with a tiny --mem-limit",
        "Free memory or restart the host with a larger `--mem-limit`; use `--snapshot none \
         --probation-ticks 0` to avoid the snapshot clone when that is acceptable.",
    ),
    error(
        "E_STATE_INVALID",
        "Live state failed structural validation",
        "After a tier-2 native signal (§7.4) the host validated the live state and it failed. \
         The process is `tainted`; `state`, `resume`, `tick`, `eval`, `exec` (including `call`), \
         `patch`, code-mode `rollback` and `checkpoint` return this code before touching the \
         state. Metadata requests, shutdown and snapshot-mode `rollback` remain available.",
        "zorn state counter   # after a SIGSEGV in a native provider",
        "Run `zorn rollback <target> --mode snapshot` to restore an independent retained \
         snapshot, or restart the cell from its last checkpoint with `zorn run <cell> \
         --store --restore`.",
    ),
    // ---------------------------------------------------------------- state (§8.2)
    error(
        "E_PATH_INVALID",
        "Invalid state path",
        "`state --path` names a field that does not exist, indexes something that is not an \
         array or arena, uses an out-of-range array index or a dead arena handle, or is \
         syntactically malformed. Nothing was changed.",
        "zorn state counter --path cnt",
        "List the root with `zorn state <target> --depth 1` and use an existing path, \
         e.g. `count`, `parts`, `parts[3].pos`.",
    ),
    error(
        "E_PATH_NONE",
        "State path goes through None",
        "`state --path` descends into an `Option` value that is currently `None`, so the rest \
         of the path does not exist. Nothing was changed.",
        "zorn state counter --path target.x   # target is None",
        "Read the option itself (`--path target`) and only descend into it when it is `Some`.",
    ),
    // ---------------------------------------------------------------- patch gates (§7.3)
    error(
        "E_LOAD_FAILED",
        "Bundle could not be loaded",
        "Gate 1 of `patch`, `eval` and `exec`: the host could not copy the shared object into \
         its private generation directory, `dlopen` failed, the image does not export \
         `zorn_cell_describe` / `zorn_unit_describe`, or the descriptor is malformed. The request \
         was rejected (`rolled_back: false`); the active generation is unchanged.",
        "zorn patch counter patch.zorn   # bundle deleted or truncated meanwhile",
        "Rebuild the bundle with the same CLI (`zorn build`, or let `patch` / `eval` build \
         it) and resubmit; `error.message` carries the `dlopen` reason.",
    ),
    error(
        "E_ABI_MISMATCH",
        "Runtime ABI mismatch",
        "Gate 1: the loaded descriptor's `abi_version` or `descriptor_size` differs from the \
         host's (ZORN_RT_ABI_VERSION = 1). The bundle was produced by an incompatible code \
         generator. The request was rejected; the active generation is unchanged.",
        "zorn patch counter old-toolchain.zornbundle",
        "Rebuild the bundle with a CLI that matches the running host (same checkout) and \
         resubmit.",
    ),
    error(
        "E_CELL_MISMATCH",
        "Bundle is for another cell",
        "Gate 1: the descriptor's `cell_name` is not the name of the cell this host runs. The \
         request was rejected; the active generation is unchanged.",
        "zorn patch counter other_cell_patch.zorn",
        "Send the patch to the right target (`zorn list`), or fix the cell name in the \
         `patch <cell> base #HASH` header.",
    ),
    error(
        "E_BUNDLE_MISMATCH",
        "Loaded image is not the submitted program",
        "Gate 1: the `ir_hash` of the loaded descriptor differs from the request's `ir_hash`, \
         so the image on disk is not the program that was submitted (e.g. a stale or replaced \
         file). The request was rejected; the active generation is unchanged.",
        "zorn patch counter patch.zorn   # .so overwritten between build and submit",
        "Rebuild the bundle into a fresh content-addressed file and resubmit; never rewrite a \
         bundle in place.",
    ),
    error(
        "E_STATE_HASH_MISMATCH",
        "Migration does not fit the live state type",
        "Gate 2: the state type changes but the artifact has no `migrate`, or its \
         `migrate_from_hash` differs from the active `state_type_hash`, or the descriptor's \
         migration fields are inconsistent. Checked before any candidate is allocated. The \
         patch was rejected (`rolled_back: false`); the active generation is unchanged.",
        "zorn patch counter add_field.zorn   # adds a state field without migrate",
        "Re-read `zorn inspect <target>` for the current `state_type_hash`, then add or \
         rebase a `migrate` block that reads the current state type.",
    ),
    error(
        "E_IMPORT_UNAVAILABLE",
        "Import not provided by the platform",
        "Gate 2 of `patch`, `eval`, `exec`: an import of the bundle is not in the host's \
         platform table under that name and canonical signature. The request was rejected; \
         the active generation is unchanged.",
        "extern fn zorn_sdl_open() -> u64;   # in a patch",
        "Use only imports listed by `zorn-host --print-platform` with their exact \
         signatures; new native functions require a platform provider, not an `extern`.",
    ),
    error(
        "E_CAP_NOT_GRANTED",
        "Capability not granted",
        "Gate 2 of `patch`, `eval`, `exec`: an import capability or a declared cap of the \
         bundle is not in the process's granted set. A patch can never widen authority \
         implicitly. The request was rejected; the active generation is unchanged.",
        "zorn patch counter patch_with_clock.zorn   # host granted only `log`",
        "Resubmit with an explicit grant, e.g. `zorn patch <target> patch.zorn --grant \
         clock` (recorded in the history), or remove the capability use.",
    ),
    // ---------------------------------------------------------------- patch candidate / probation
    error(
        "E_MIGRATION_TRAP",
        "Migration trapped",
        "The patch's `migrate` raised a trap while building the candidate state (gate 3). The \
         old state was only read; the patch was rejected (`rolled_back: false`, recorded as \
         `rejected`) and the active generation and its state are untouched. The trap is in \
         `details.fault`.",
        "migrate { new.ratio = old.a / old.b; }   # with old.b == 0",
        "Fix the expression named in `details.fault` (guard the division, check the option, \
         bound the index) and resubmit the patch.",
    ),
    error(
        "E_MIGRATION_TIMEOUT",
        "Migration exceeded its deadline",
        "The patch's `migrate` did not finish within `deadline_ms` (default 200) and was \
         stopped at a safepoint with TRAP_DEADLINE. The patch was rejected (`rolled_back: \
         false`); the active generation and its state are untouched.",
        "zorn patch counter big_migration.zorn --deadline-ms 5",
        "Resubmit with a larger `--deadline-ms`, or make the migration cheaper (no unbounded \
         loops).",
    ),
    error(
        "E_INVARIANT_VIOLATION",
        "Invariant violated",
        "A cell invariant evaluated to false (or trapped, which counts as a violation). From \
         `patch`/`rollback`: at the pre-commit gate the patch is rejected (`rolled_back: \
         false`); during probation the previous generation is restored on its pre-patch state \
         (`rolled_back: true`). From `exec` the snapshot is restored (`details.restored: \
         true`). From `resume` the cell stays parked. The invariant's text is in \
         `details.fault`.",
        "zorn exec counter 'state.count = -1;'   # invariant: count >= 0",
        "Change the code or state so the invariant in `details.fault` holds (e.g. add a \
         `migrate` that repairs the field, or fix the statements), then resubmit.",
    ),
    error(
        "E_PROBATION_TRAP",
        "Patch trapped during probation",
        "The new generation was activated and trapped during one of its `probation_ticks` \
         steps. The host restored the previous generation on its pre-patch state, unloaded \
         the candidate and recorded the attempt as `rolled_back` (`details.rolled_back: \
         true`). The generation number of the attempt stays used. Log lines issued during \
         probation remain observable.",
        "zorn patch counter patch.zorn   # new step divides by zero on tick 1",
        "Fix the expression named in `details.fault` and resubmit; `zorn verify <target> \
         <patch.zorn>` checks it against the live program first.",
    ),
    error(
        "E_PROBATION_TIMEOUT",
        "Patch exceeded its deadline during probation",
        "A probation step of the new generation (or its invariant check) did not finish \
         within `deadline_ms` (default 200). The previous generation was restored on its \
         pre-patch state (`details.rolled_back: true`).",
        "zorn patch counter slow_step.zorn --deadline-ms 1",
        "Make the step cheaper or resubmit with a larger `--deadline-ms`.",
    ),
    // ---------------------------------------------------------------- rollback (§7.6)
    error(
        "E_ROLLBACK_NEEDS_MIGRATION",
        "Code rollback across a state type change",
        "`rollback --mode code` reactivates older code on the current state, which requires an \
         equal `state_type_hash`. The target generation has a different state type. Nothing \
         was changed.",
        "zorn rollback counter --gen 1   # gen 2 added a state field",
        "Write a forward patch that restores the old code with a `migrate`, or use `zorn \
         rollback <target> --gen N --mode snapshot` to restore code and state together.",
    ),
    error(
        "E_ROLLBACK_UNAVAILABLE",
        "Rollback target not retained",
        "No rollback target exists: without `--gen` there is no superseded generation in the \
         history ring whose `ir_hash` differs from the active one, or the named generation (or, \
         in snapshot mode, its snapshot) is no longer retained. Nothing was changed.",
        "zorn rollback counter   # nothing was ever patched",
        "Pick a retained generation from `zorn history <target>`, keep more snapshots \
         with `--snapshots N`, or write a forward patch instead.",
    ),
    // ---------------------------------------------------------------- resume / pause / tick (§7.5)
    error(
        "E_NOT_PARKED",
        "Cell is running",
        "`resume` applies only to a parked or paused cell; this cell is running. Nothing was \
         changed.",
        "zorn resume counter   # cell is running",
        "Nothing to do; check `zorn inspect <target>` for the status.",
    ),
    error(
        "E_NOT_PAUSED",
        "Cell is not paused",
        "`tick` runs steps synchronously only while the cell is paused. Nothing was changed.",
        "zorn tick counter 1   # cell is running",
        "Run `zorn pause <target>` first, then `zorn tick <target> N`.",
    ),
    error(
        "E_STEP_TRAP",
        "Step trapped during tick",
        "A step run by `tick` raised a trap. The cell is now parked with its state exactly as \
         the trap left it; the fault is in `details.fault` and in `inspect`.",
        "zorn tick counter 1   # step indexes past the array end",
        "Inspect with `zorn state` / `eval`, repair with `exec` or a patch (a successful \
         patch resumes the cell), or `zorn resume <target>` if the state is fine.",
    ),
    error(
        "E_STEP_TIMEOUT",
        "Step exceeded its deadline during tick",
        "A step run by `tick` exceeded `--step-deadline-ms` and was stopped with \
         TRAP_DEADLINE. The cell is parked with its state intact; the fault is in \
         `details.fault`.",
        "zorn tick counter 1   # host started with --step-deadline-ms 1",
        "Fix the slow loop with a patch (which resumes the cell), or restart with a larger \
         `--step-deadline-ms` and `zorn resume <target>`.",
    ),
    // ---------------------------------------------------------------- eval / exec (§8.6)
    error(
        "E_UNIT_STALE_BASE",
        "Unit built against another generation",
        "An `eval`/`exec`/`call` unit's `base_ir_hash` (or `state_type_hash`) does not match \
         the running generation, typically because the cell was patched between compiling and \
         submitting. Nothing ran.",
        "zorn eval counter 'state.count'   # racing a patch",
        "Rerun the same `zorn eval` / `exec` / `call` command; the CLI rebuilds the unit \
         against the current `zorn source <target>`.",
    ),
    error(
        "E_EVAL_TRAP",
        "eval trapped",
        "The `eval` expression (or a pure `call`) raised a trap. `eval` reads the state \
         read-only, so nothing was modified and the cell continues as before. The trap is in \
         `details.fault`.",
        "zorn eval counter 'unwrap(state.target)'   # target is None",
        "Fix the expression named in `details.fault` (e.g. `unwrap_or`, bounds check) and \
         rerun.",
    ),
    error(
        "E_EVAL_TIMEOUT",
        "eval exceeded its deadline",
        "The `eval` unit ran longer than `deadline_ms` (default 200) and was stopped with \
         TRAP_DEADLINE. Nothing was modified.",
        "zorn eval counter 'slow_sum(in state)'",
        "Query a smaller part of the state, or rerun with a larger deadline.",
    ),
    error(
        "E_EXEC_TRAP",
        "exec trapped and was restored",
        "The `exec` statements (or a mutating `call`) raised a trap. The host restored the \
         snapshot taken before the unit ran (`details.restored: true`), so the cell state is \
         unchanged; log lines already written remain. The trap is in `details.fault`.",
        "zorn exec counter 'state.count = state.count / 0;'",
        "Fix the statement named in `details.fault` and rerun `zorn exec`.",
    ),
    error(
        "E_EXEC_TIMEOUT",
        "exec exceeded its deadline and was restored",
        "The `exec` unit ran longer than `deadline_ms` (default 200) and was stopped with \
         TRAP_DEADLINE; the snapshot was restored (`details.restored: true`).",
        "zorn exec counter 'while true { }'",
        "Bound the loop in the statements, or rerun with a larger deadline.",
    ),
    // ---------------------------------------------------------------- store & checkpoints (§7.8)
    error(
        "E_NO_STORE",
        "No durable store configured",
        "`checkpoint` needs a durable store, or the managed daemon was asked to reopen a \
         directory without a bootstrapped store. No new store was initialized.",
        "zorn checkpoint counter   # host started without --store",
        "For standalone checkpoints, start with `zorn run <file> --store [DIR]`. For a \
         managed cell, select its original store or bootstrap an empty one with `--initial`.",
    ),
    error(
        "E_STORE_WRITE",
        "Store write failed before publication",
        "Writing, renaming or syncing an artifact or checkpoint failed before the journal \
         record was appended, so the operation (`patch`, `rollback`, `checkpoint`) was vetoed. \
         The previous commit, state and grants survive unchanged.",
        "zorn patch counter patch.zorn   # store disk full",
        "Free space or fix permissions. For a managed proposal, query the existing ID first. \
         A `not_committed` receipt is final; replaying it will not dispatch anything.",
    ),
    error(
        "E_STORE_LOCKED",
        "Store or managed runtime directory is already in use",
        "A running host owns the store, or a supervisor owns the managed store or runtime \
         directory. The competing process cannot take over; the existing owner is unaffected.",
        "zorn run counter.zorn --store   # a second time, while the first still runs",
        "Use the existing host (standalone) or the existing agent/operator endpoint (managed). \
         Stop its owner cleanly before restarting; do not delete locks or sockets.",
    ),
    error(
        "E_STORE_CORRUPT",
        "Store records or referenced data are corrupt",
        "A complete record is invalid, a referenced managed source is missing, or the \
         host's recovered lineage disagrees with the control ledger. This is not a torn \
         final line or evidence that a proposal never existed.",
        "zorn run counter --store   # journal.ndjson edited by hand",
        "Restore a consistent backup. For a managed store, restore `control/` and `cell/` \
         together. Do not edit the journals or discard a receipt to force a retry.",
    ),
    error(
        "E_STORE_MISMATCH",
        "Launch arguments disagree with the store",
        "At restart with a non-empty store, the given file or bundle has a program hash other \
         than the store's active record, the cell name given to `run <cell-name> --store DIR` \
         is not the stored head's cell name (`details.cell_name`, `details.store_cell_name`), \
         or an explicit `--grant` set differs from the stored grants. The host refuses before \
         it writes anything, rather than silently change program, cell or authority.",
        "zorn run counter_v1.zorn --store   # the store's head is a patched program",
        "Start with just the cell name (`zorn run counter --store`) to run the stored \
         artifact, and apply new code with `zorn patch`; give the store's own cell name \
         or the right `--store DIR`; drop the differing `--grant`.",
    ),
    error(
        "E_CHECKPOINT_INVALID",
        "Checkpoint is malformed",
        "A checkpoint file failed decoding or structural validation (length, CRC, bools, \
         option tags, enum discriminants, arena free lists). The candidate is discarded; the \
         live domain, counters and journal are unchanged. At restart an optional checkpoint \
         may fall back to an older valid one.",
        "zorn run counter --store --restore   # truncated checkpoints/12.zornstate",
        "Restart without `--restore` (runs `init`), or restore an older valid checkpoint; never \
         edit `.zornstate` files.",
    ),
    error(
        "E_CHECKPOINT_TARGET",
        "Checkpoint is for another target",
        "The checkpoint's target triple differs from the verified manifest and this host, so \
         its native layout cannot be used. The checkpoint was not loaded.",
        "zorn run counter --store --restore   # store copied from an aarch64 machine",
        "Restore on a host of the checkpoint's target, or start without `--restore`.",
    ),
    error(
        "E_CHECKPOINT_LINEAGE_BROKEN",
        "Checkpoint lineage is broken",
        "Restart with `--restore` could not connect a valid checkpoint to the active commit: a \
         parent link is broken, an artifact is missing, or a required state anchor cannot be \
         recovered. Start-up fails; nothing is replayed.",
        "zorn run counter --store --restore   # artifacts/<id>/ deleted",
        "Restore the missing store files from a backup, or start without `--restore` to run \
         `init` on the active code.",
    ),
    // ---------------------------------------------------------------- host start-up
    error(
        "E_INIT_FAILED",
        "Host start-up failed",
        "`zorn-host` could not start the cell: the cell's `init` trapped or the \
         invariants failed after `init` (there is no state to park), recovered state was \
         invalid, the bundle could not be loaded, or a host resource (socket directory, \
         signal handlers, cell thread) could not be set up. The host exits with a non-zero \
         status; no process is left running.",
        "zorn run counter.zorn   # init asserts a false condition",
        "Read `error.message` / `details.fault`, fix `init` or the invariants (or the named \
         resource, e.g. socket directory permissions) and run again.",
    ),
    error(
        "E_USAGE",
        "Command-line usage error",
        "A command was invoked with missing, unknown or malformed arguments or flags (an \
         `zorn` subcommand or `zorn-host` itself). Nothing was started or sent; exit \
         code 2.",
        "zorn-host --tick-ms abc counter.so",
        "Correct the arguments as described in `error.message`; see DESIGN.md §8.3 for the \
         flags.",
    ),
    // ---------------------------------------------------------------- CLI side (§8.3)
    error(
        "E_TARGET_NOT_FOUND",
        "No process matches the target",
        "No running process matches the `<target>` (cell name, `<name>-<pid>`, pid or socket \
         path) in the runtime directory (`$ZORN_RUNTIME_DIR`, `$XDG_RUNTIME_DIR/zorn`, \
         or `/tmp/zorn-$UID`). Nothing was sent; exit code 3.",
        "zorn inspect countr",
        "Run `zorn list` to see running processes and use one of their names, or start \
         the cell with `zorn run`.",
    ),
    error(
        "E_TARGET_AMBIGUOUS",
        "Target matches several processes",
        "The cell name matches more than one running process; the candidates are listed in \
         `details`. Nothing was sent; exit code 3.",
        "zorn inspect counter   # two counter hosts are running",
        "Repeat the command with a unique target from `details`, e.g. `counter-12345` or the \
         pid.",
    ),
    error(
        "E_TRANSPORT",
        "Request outcome could not be confirmed",
        "The connection failed, the reply was incomplete or untrustworthy, or the managed \
         supervisor could not confirm a durable decision. A sent request may already have \
         taken effect. Exit code 3.",
        "zorn patch counter patch.zorn   # host stopped while patching",
        "In managed mode query the same proposal_id, on a fresh stream if necessary; never \
         retry with a new nonce. In standalone mode inspect the host and its history.",
    ),
    error(
        "E_HOST_NOT_FOUND",
        "zorn-host binary not found",
        "`zorn run` could not locate the `zorn-host` binary: not via \
         `$ZORN_HOST`, not next to the `zorn` executable, and not in `runtime/build/` \
         of a source checkout. Nothing was started.",
        "zorn run counter.zorn   # runtime not built",
        "Build the runtime (`make -C runtime all`) or set `ZORN_HOST=/path/to/zorn-host`.",
    ),
    error(
        "E_HOST_START",
        "Host failed before it was ready",
        "`zorn-host` exited or failed before printing its ready line \
         (`{\"ready\": true, ...}`). The host's own error (often E_INIT_FAILED or E_USAGE) and \
         output are in `details`. No process is left running.",
        "zorn run broken_init.zorn",
        "Read the host error in `details` and fix its cause (e.g. the cell's `init`, a flag, \
         or the socket directory), then run again.",
    ),
    error(
        "E_IO",
        "File could not be read or written",
        "The CLI could not read an input file or write an output file (missing file, \
         permissions, full disk). Nothing was sent to a process.",
        "zorn check missing.zorn",
        "Fix the path or permissions named in `error.message` and rerun.",
    ),
    // ---------------------------------------------------------------- managed transfers (§8.5.1)
    error(
        "E_PROTOCOL_VERSION",
        "Managed protocol version unavailable",
        "The offered protocol versions have no supported match, or the operation requires a \
         different version. `details.supported` lists the versions allowed for the current \
         negotiation phase; a negotiation version error closes the stream.",
        "A client offers wire 3 to a peer that supports only wire 2.",
        "Use a fresh channel with a version in `details.supported`, if it supports the needed \
         operation; otherwise upgrade the peer.",
    ),
    error(
        "E_TRANSFER_STATE",
        "Transfer cannot be used",
        "The transfer is unknown, expired, foreign, used in the wrong direction, sealed, \
         incomplete, or addressed with an invalid range or a conflicting duplicate. \
         `details.reason` identifies the condition; upload errors for incomplete, range and \
         conflict include `details.next_offset`. No transfer error changes cell state.",
        "A put_chunk request starts beyond the accepted upload prefix.",
        "For an active upload, inspect put_status and continue at next_offset. Reopen an \
         expired or unknown transfer; use the same authorized role and exact bytes.",
    ),
    error(
        "E_TRANSFER_INVALID",
        "Transfer bytes failed validation",
        "A chunk or complete object failed validation: `details.reason` is encoding, length, \
         digest or utf8. A failed whole-object check discards the upload; no transfer error \
         starts a build or changes cell state.",
        "A put_chunk request supplies a digest that does not match its decoded bytes.",
        "Check the encoding, byte length, SHA-256 and UTF-8 as applicable. Reopen a discarded \
         upload and transfer the exact intended bytes.",
    ),
    error(
        "E_TRANSFER_LIMIT",
        "Transfer resource limit reached",
        "A deployment or local transfer budget was exhausted. `details.resource` identifies \
         storage, memory, time_ms or in_flight, and `details.limit` gives its configured \
         bound. No transfer error changes cell state or grants.",
        "Opening an upload would exceed the available staging storage budget.",
        "Release unused transfers or ask the operator to adjust the named budget before \
         retrying.",
    ),
    // ---------------------------------------------------------------- navigation (§8.8)
    error(
        "E_NAVIGATION_DENIED",
        "Navigation outside the authorized scope",
        "The requested view or edit guard is outside the authority granted to this client. \
         The request is refused before resolving identities or reporting a live base.",
        "A delegated view requests a window it was not authorized to inspect.",
        "Use an authorized view or ask the operator to explicitly authorize the needed scope.",
    ),
    error(
        "E_NAVIGATION_STALE_BASE",
        "Navigation base has changed",
        "The requested generation-scoped base no longer matches the published base. \
         `details.expected` and `details.actual` contain the requested and current bases. \
         A guarded edit is refused before it runs.",
        "A navigation request uses a base from before another committed edit.",
        "Obtain a fresh authorized observation, inspect the changes and repeat the query or \
         prepare a new guarded edit against that base.",
    ),
    error(
        "E_NAVIGATION_STALE_SELECTION",
        "Visual selection can no longer be validated",
        "A guarded edit's retained frame, object lifetime or property owner no longer \
         validates. `details.reason` is frame, object or owner. The edit was not executed.",
        "A selected object was removed before a guarded edit reached the mutation gate.",
        "Obtain a current frame, select the intended object and property again, and prepare a \
         new guarded edit.",
    ),
    // ---------------------------------------------------------------- observation edits (§8.8.2)
    error(
        "E_EDIT_SCOPE_MISMATCH",
        "Edit scope differs from the located owner",
        "An observation-guided edit names a scope (`details.requested`) other than the kind of \
         the owner the selection resolved to (`details.resolved`), or a producer patch changes \
         more than the located function (`details.changed`, `added`, `removed`). Nothing ran.",
        "An instance-only color request selects a sprite whose fill comes from a shared material.",
        "Locate again and edit with the reported scope, or select the intended instance; keep a \
         producer patch to the one located function plus new helper functions.",
    ),
    error(
        "E_EDIT_UNSUPPORTED",
        "Owner cannot take an observation-guided edit",
        "The located owner has no state binding, an edited value is not a boolean or integer, or \
         the base belongs to a managed host. `details.reason` names the case; a managed producer \
         edit carries `details.proposal` for the managed proposal path. Nothing ran.",
        "A renderer reports an owner in an object space the frontend did not bind to state.",
        "Declare a space or material binding in the frontend, edit the value through `exec`, or \
         submit the proposal through the managed path.",
    ),
    // ---------------------------------------------------------------- traps (§4.8, §7.1, §7.4)
    trap(
        "TRAP_INT_OVERFLOW",
        "Integer overflow",
        concat!(
            "An integer `+`, `-`, `*` or unary `-` produced a result that does not fit the type \
             (signed and unsigned alike), or `MIN / -1` was computed.",
            trap_outcome!()
        ),
        "let x: u8 = 200u8 + 100u8;",
        "Use a wider type, check the bounds first, or use `wrapping_add` / `wrapping_sub` / \
         `wrapping_mul` when modular arithmetic is intended.",
    ),
    trap(
        "TRAP_DIV_ZERO",
        "Division by zero",
        concat!("An integer `/` or `%` had a zero divisor.", trap_outcome!()),
        "let r = total / count;   # count == 0",
        "Guard the division: `if count != 0 { r = total / count; }`.",
    ),
    trap(
        "TRAP_SHIFT_RANGE",
        "Shift amount out of range",
        concat!(
            "The amount of a `<<` or `>>` was greater than or equal to the bit width of the type.",
            trap_outcome!()
        ),
        "let y = 1u32 << n;   # n == 32",
        "Check `n < 32` (the bit width) before shifting.",
    ),
    trap(
        "TRAP_CAST_RANGE",
        "Value not representable in cast target",
        concat!(
            "`cast<T>(e)` got a value that `T` cannot represent: an out-of-range integer, a NaN \
             or out-of-range float converted to an integer, or a `u32` that is no variant of \
             the enum.",
            trap_outcome!()
        ),
        "let b = cast<u8>(300i32);",
        "Check the range before casting, or use `truncate<T>(e)` when the low bits are wanted.",
    ),
    trap(
        "TRAP_INDEX_OOB",
        "Array index out of bounds",
        concat!("An array was indexed with `i >= N`.", trap_outcome!()),
        "state.slots[i] = 0;   # i == 8 for [u8; 8]",
        "Check `i < N` before indexing, or clamp the index.",
    ),
    trap(
        "TRAP_STALE_HANDLE",
        "Stale arena handle",
        concat!(
            "An arena place `a[h]` used a handle whose slot is no longer occupied (freed, and \
             possibly reused with a newer generation).",
            trap_outcome!()
        ),
        "arena_free(inout state.parts, h); state.parts[h].x = 1.0;",
        "Test `arena_contains(in a, h)` first or read with `arena_get(in a, h)` (an Option), \
         and drop handles when their element is freed.",
    ),
    trap(
        "TRAP_UNWRAP_NONE",
        "unwrap of None",
        concat!("`unwrap(o)` was called on `None`.", trap_outcome!()),
        "let t = unwrap(state.target);   # target is None",
        "Use `match`, `is_some(o)` or `unwrap_or(o, default)` instead of `unwrap`.",
    ),
    trap(
        "TRAP_ASSERT",
        "Assertion failed",
        concat!("An `assert e;` statement found `e` false.", trap_outcome!()),
        "assert state.count < 100;",
        "Fix the logic that broke the asserted condition (see `details.fault.expr`), or repair \
         the state with `zorn exec`.",
    ),
    trap(
        "TRAP_OOM",
        "Allocation failed in cell code",
        concat!(
            "An allocation in cell code (e.g. `arena_alloc`) failed or exceeded the byte quota \
             of its allocation domain (`--mem-limit`, applied to each domain separately). It is \
             not a system-wide failure: arenas owned by the abandoned call are reclaimed.",
            trap_outcome!()
        ),
        "arena_alloc(inout state.parts, p);   # in an unbounded loop",
        "Bound the growth (free elements, cap the count), or restart the host with a larger \
         `--mem-limit`.",
    ),
    trap(
        "TRAP_STACK_OVERFLOW",
        "Stack limit exceeded",
        concat!(
            "A function entry found the stack below the cell's stack limit, typically through \
             deep or unbounded recursion. The check runs before the body, so the overflow is \
             detected synchronously, never via a guard-page fault.",
            trap_outcome!()
        ),
        "fn f(n: u64) -> u64 { return f(n + 1); }",
        "Bound the recursion depth or rewrite the recursion as a loop.",
    ),
    trap(
        "TRAP_DEADLINE",
        "Deadline exceeded",
        concat!(
            "A guarded call (a step with `--step-deadline-ms`, a migration, a probation step, an \
             `eval` or `exec`) exceeded its deadline; the watchdog requested a stop and the next \
             safepoint (loop back-edge or function entry) raised it. In this phase-specific \
             form it is reported as E_STEP_TIMEOUT, E_MIGRATION_TIMEOUT, E_PROBATION_TIMEOUT, \
             E_EVAL_TIMEOUT or E_EXEC_TIMEOUT. If the call was stuck in native code and never \
             reached a safepoint, the watchdog forced it out with a signal; the fault then has \
             `forced: true` and the process is `tainted`.",
            trap_outcome!()
        ),
        "zorn patch counter slow.zorn --deadline-ms 1",
        "Make the code cheaper (bound its loops and recursion), or raise the deadline \
         (`--deadline-ms`, `--step-deadline-ms`).",
    ),
    trap(
        "TRAP_INTERRUPT",
        "Interrupted on request",
        concat!(
            "`zorn interrupt <target>` asked the running entry to stop; the next safepoint \
             raised this trap. `interrupt` is a no-op when no entry is running, so it never \
             hits a later, unrelated invocation.",
            trap_outcome!()
        ),
        "zorn interrupt counter   # while a step loops forever",
        "Fix the runaway loop with a patch (a successful patch resumes the parked cell), or \
         `zorn resume <target>` if it was a one-off.",
    ),
    trap(
        "TRAP_INVALID_STATE",
        "Impossible value in state",
        concat!(
            "A value no verified program can produce was found, e.g. an enum discriminant that \
             no variant has. It means the state was corrupted from outside the language (a \
             native provider or runtime bug).",
            trap_outcome!()
        ),
        "match state.mode { ... }   # mode holds discriminant 7 of a 3-variant enum",
        "Restore an earlier good state with `zorn rollback <target> --mode snapshot` or a \
         checkpoint, and report the provider or runtime bug.",
    ),
    trap(
        "TRAP_SIGNAL",
        "Native signal (tier-2 backstop)",
        "A SIGSEGV, SIGBUS, SIGFPE, SIGILL or SIGABRT arrived while cell code was guarded \
         (numeric code 100 + signal number; `details.fault.signal`). Verified code cannot cause \
         this: it indicates a bug in a native provider, the code generator or the runtime. The \
         host jumped out of the handler on a best-effort basis, treated the event like a trap \
         (park, rollback or restore by phase), marked the process `tainted` for the rest of \
         its life, and validated the affected state (`fault.validation`); if the live state \
         failed validation, state-touching requests return E_STATE_INVALID.",
        "a native provider dereferences a null pointer during a step",
        "Restart the process from its last checkpoint (`zorn run <cell> --store --restore`) \
         or restore a snapshot with `zorn rollback <target> --mode snapshot`, and report \
         the native bug.",
    ),
    trap(
        "TRAP_UNKNOWN",
        "Unknown trap code",
        "The host received a trap code it has no name for (neither one of the 13 codes of \
         ABI 1 nor a signal code above 100); the number is in `details.fault.code`. Code \
         generated for ABI 1 raises only the named codes, so this indicates a code-generator \
         or runtime bug. The event is handled like any other trap for its phase.",
        "a bundle from a mismatched code generator raises trap code 42",
        "Rebuild the bundle with the CLI matching the running host and resubmit; if it \
         persists, report the bug with `details.fault`.",
    ),
];

/// Looks up a runtime error code or trap name.
#[cfg(test)]
pub fn lookup(code: &str) -> Option<&'static RuntimeCode> {
    RUNTIME_CODES.iter().find(|c| c.code == code)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    /// Every `E_…` code in DESIGN.md §8.2 (from `### 8.2 NDJSON Wire Protocol` to `### 8.3`).
    const DESIGN_8_2_CODES: &[&str] = &[
        "E_ABI_MISMATCH",
        "E_BAD_REQUEST",
        "E_BUNDLE_MISMATCH",
        "E_CAP_NOT_GRANTED",
        "E_CELL_BUSY",
        "E_CELL_MISMATCH",
        "E_EVAL_TIMEOUT",
        "E_EVAL_TRAP",
        "E_EXEC_TIMEOUT",
        "E_EXEC_TRAP",
        "E_IMPORT_UNAVAILABLE",
        "E_INVARIANT_VIOLATION",
        "E_LOAD_FAILED",
        "E_MIGRATION_TIMEOUT",
        "E_MIGRATION_TRAP",
        "E_NOT_PARKED",
        "E_NOT_PAUSED",
        "E_NO_STORE",
        "E_OOM",
        "E_PATCH_STALE_BASE",
        "E_PATH_INVALID",
        "E_PATH_NONE",
        "E_PROBATION_TIMEOUT",
        "E_PROBATION_TRAP",
        "E_ROLLBACK_NEEDS_MIGRATION",
        "E_ROLLBACK_UNAVAILABLE",
        "E_SHUTTING_DOWN",
        "E_STATE_HASH_MISMATCH",
        "E_STATE_INVALID",
        "E_STEP_TIMEOUT",
        "E_STEP_TRAP",
        "E_STORE_WRITE",
        "E_UNIT_STALE_BASE",
        "E_UNKNOWN_METHOD",
    ];

    /// Every trap name of `zorn_trap_name` in `runtime/include/zorn_rt.h`.
    const RUNTIME_TRAP_NAMES: &[&str] = &[
        "TRAP_INT_OVERFLOW",
        "TRAP_DIV_ZERO",
        "TRAP_SHIFT_RANGE",
        "TRAP_CAST_RANGE",
        "TRAP_INDEX_OOB",
        "TRAP_STALE_HANDLE",
        "TRAP_UNWRAP_NONE",
        "TRAP_ASSERT",
        "TRAP_OOM",
        "TRAP_STACK_OVERFLOW",
        "TRAP_DEADLINE",
        "TRAP_INTERRUPT",
        "TRAP_INVALID_STATE",
        "TRAP_SIGNAL",
        "TRAP_UNKNOWN",
    ];

    fn crate_codes() -> BTreeSet<&'static str> {
        zorn_syntax::DIAG_CODES
            .iter()
            .map(|c| c.code)
            .chain(zorn_ir::DIAG_CODES.iter().map(|c| c.code))
            .chain(zorn_check::DIAG_CODES.iter().map(|c| c.code))
            .chain(zorn_codegen_c::DIAG_CODES.iter().map(|c| c.code))
            .collect()
    }

    fn well_formed(code: &str) -> bool {
        let rest = code
            .strip_prefix("E_")
            .or_else(|| code.strip_prefix("TRAP_"));
        matches!(rest, Some(r) if !r.is_empty()
            && r.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_'))
    }

    #[test]
    fn table_is_well_formed() {
        let mut seen = BTreeSet::new();
        for c in RUNTIME_CODES {
            assert!(seen.insert(c.code), "duplicate code {}", c.code);
            assert!(well_formed(c.code), "malformed code {}", c.code);
            let expected = if c.code.starts_with("TRAP_") {
                RuntimeKind::Trap
            } else {
                RuntimeKind::Error
            };
            assert_eq!(c.kind, expected, "kind of {}", c.code);
            for (field, text) in [
                ("title", c.title),
                ("explanation", c.explanation),
                ("example", c.example),
                ("remedy", c.remedy),
            ] {
                assert!(!text.trim().is_empty(), "{} of {} is empty", field, c.code);
            }
            assert_eq!(lookup(c.code), Some(c));
        }
        assert_eq!(lookup("E_NO_SUCH_CODE"), None);
    }

    #[test]
    fn no_overlap_with_crate_tables() {
        let crates = crate_codes();
        for c in RUNTIME_CODES {
            assert!(
                !crates.contains(c.code),
                "{} is already in a crate table",
                c.code
            );
        }
    }

    #[test]
    fn covers_design_8_2() {
        // Codes that a compiler crate already documents (e.g. E_PATCH_STALE_BASE, which the
        // patch verifier and the host gate share) are served from that crate's table.
        let crates = crate_codes();
        for code in DESIGN_8_2_CODES {
            assert!(
                lookup(code).is_some() || crates.contains(code),
                "{code} has no explanation"
            );
        }
    }

    #[test]
    fn covers_runtime_trap_names() {
        for name in RUNTIME_TRAP_NAMES {
            let entry = lookup(name).unwrap_or_else(|| panic!("{name} is missing"));
            assert_eq!(entry.kind, RuntimeKind::Trap);
        }
        let traps = RUNTIME_CODES
            .iter()
            .filter(|c| c.kind == RuntimeKind::Trap)
            .count();
        assert_eq!(traps, RUNTIME_TRAP_NAMES.len());
    }

    /// Extracts every `"E_[A-Z0-9_]+"` string literal from C source text.
    fn error_literals(text: &str) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        let bytes = text.as_bytes();
        let mut i = 0;
        while let Some(pos) = text[i..].find("\"E_") {
            let start = i + pos + 1;
            let mut end = start + 2;
            while end < bytes.len()
                && (bytes[end].is_ascii_uppercase()
                    || bytes[end].is_ascii_digit()
                    || bytes[end] == b'_')
            {
                end += 1;
            }
            if end > start + 2 && bytes.get(end) == Some(&b'"') {
                out.insert(text[start..end].to_string());
            }
            i = start;
        }
        out
    }

    #[test]
    fn covers_codes_emitted_by_runtime() {
        let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../runtime");
        let mut files = vec![std::path::PathBuf::from(format!(
            "{root}/include/zorn_rt.h"
        ))];
        for entry in std::fs::read_dir(format!("{root}/src")).expect("runtime/src") {
            let path = entry.expect("runtime/src entry").path();
            if path.extension().is_some_and(|e| e == "c") {
                files.push(path);
            }
        }
        let crates = crate_codes();
        let mut found = 0;
        for file in &files {
            let text =
                std::fs::read_to_string(file).unwrap_or_else(|e| panic!("{}: {e}", file.display()));
            for code in error_literals(&text) {
                found += 1;
                assert!(
                    lookup(&code).is_some() || crates.contains(code.as_str()),
                    "{code} (emitted in {}) has no explanation",
                    file.display()
                );
            }
        }
        assert!(found > 0, "no error codes found in the runtime sources");
    }

    #[test]
    fn literal_extraction() {
        let got = error_literals(r#"x("E_OOM"); y = "E_"; z = "E_BAD x"; "E_A1_B" "#);
        assert_eq!(got.into_iter().collect::<Vec<_>>(), ["E_A1_B", "E_OOM"]);
    }
}
