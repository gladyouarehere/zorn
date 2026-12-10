//! Offline exact-base handoffs for the inline and streaming managed clients (DESIGN §10.4).

use std::fs::{self, File};
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use zorn_cli::managed_transfer::Artifact;
use zorn_cli::managed_wire::{Nonce, SOURCE_LIMIT, SubmitParams, VerifyParams};
use serde::Serialize;
use serde_json::json;

use super::{Command, apply, diff, prepare_base};
use super::prepare_base::{LOCAL_STORAGE_BYTES, PATCH_FORMAT, PatchMetadata, local_limit};
use crate::args::{Args, Spec};
use crate::output::{Ctx, EXIT_USAGE, Failure, Outcome, Success};
use crate::pipeline::{self, Scratch};

pub const COMMAND: Command = Command {
    name: "prepare",
    summary: "prepare managed verify or submit params offline from a saved source reply",
    spec: Spec {
        usage: "zorn prepare <source-reply.json> <before.zorn | before.zornproj> <edited.zorn | edited.zornproj> [--migrate FILE] [--nonce HEX] [--base-source FILE --patch-out FILE]",
        valued: &["--migrate", "--nonce", "--base-source", "--patch-out"], flags: &[], positional: (3, 3),
    },
    run,
};

/// Every option names one explicit input; a repetition is ambiguous, never "the last one wins".
fn once(args: &Args) -> Result<(), Failure> {
    for name in COMMAND.spec.valued {
        if args.ordered.iter().filter(|(key, _)| key == name).count() > 1 {
            return Err(Failure::usage(format!("specify {name} at most once"), args.usage));
        }
    }
    Ok(())
}

fn nonce(args: &Args) -> Result<Option<Nonce>, Failure> {
    args.get("--nonce").map(|hex| hex.parse::<Nonce>().map_err(|_| {
        Failure::usage("--nonce needs exactly 32 lowercase hexadecimal digits; reuse the nonce of a submission whose reply was lost", args.usage)
    })).transpose()
}

/// Text mode prints the params object alone, so stdout can be piped into `zorn managed`.
fn params<T: Serialize>(params: &T, json: bool) -> Outcome {
    let result = serde_json::to_value(params).map_err(|e| Failure::internal(format!("cannot encode the params: {e}")))?;
    if json {
        Ok(Success::with_human(result, ""))
    } else {
        let text = serde_json::to_string(params).map_err(|e| Failure::internal(format!("cannot encode the params: {e}")))?;
        Ok(Success::with_human(result, text))
    }
}

fn run(ctx: &mut Ctx, args: &Args) -> Outcome {
    // Usage first: nothing is read when the command line is wrong.
    once(args)?;
    let nonce = nonce(args)?;
    let migrate = args.get("--migrate");
    if migrate == Some("") {
        return Err(Failure::usage("--migrate needs a file", args.usage));
    }
    match (args.get("--base-source"), args.get("--patch-out")) {
        (Some(base), Some(out)) if !base.is_empty() && !out.is_empty() => {
            return streamed(ctx, args, base, out, nonce);
        }
        (None, None) => {}
        _ => return Err(Failure::usage("--base-source and --patch-out require a file each and must be used together", args.usage)),
    }
    let checked = prepare_base::check(ctx, &args.pos[0], &args.pos[1])?;
    let edited = pipeline::check_file(ctx, &args.pos[2])?;
    let derivation = apply::derive(ctx, &checked.base, &edited, migrate, "<derived-patch>",
        diff::ceiling(&edited), None, None)?;
    let source = derivation.verified.source;
    if source.len() > SOURCE_LIMIT {
        return Err(Failure::new(EXIT_USAGE, "E_USAGE",
            format!("the derived patch has {} bytes; managed source is limited to {SOURCE_LIMIT} UTF-8 bytes", source.len()),
            json!({"reason": "limit", "limit": "patch_bytes", "bytes": source.len()})));
    }
    let base_ir_hash = checked.base.ir_hash.parse()
        .map_err(|e| Failure::internal(format!("the checked base hash is not a full hash: {e}")))?;
    let base_commit = checked.commit_id;
    match nonce {
        None => params(&VerifyParams { base_commit, base_ir_hash, source }, ctx.json),
        Some(nonce) => params(&SubmitParams { base_commit, base_ir_hash, source, nonce }, ctx.json),
    }
}

fn streamed(ctx: &mut Ctx, args: &Args, base_source: &str, output: &str, nonce: Option<Nonce>) -> Outcome {
    const TIME: Duration = Duration::from_secs(120);
    let began = Instant::now();
    let time = || {
        if began.elapsed() >= TIME { Err(local_limit("time_ms", TIME.as_millis() as u64)) } else { Ok(()) }
    };

    let mut inputs = Vec::new();
    let checked = prepare_base::check_streamed(ctx, &args.pos[0], &args.pos[1], base_source, &mut inputs)?;
    time()?;
    let edited = prepare_base::check_program(ctx, &args.pos[2], &mut inputs)?;
    let blocks = if let Some(path) = args.get("--migrate") {
        let bytes = prepare_base::budgeted_snapshot(path, &mut inputs)?;
        apply::migration_from_bytes(&bytes, path, &checked.base)?
    } else { Vec::new() };
    let output = Path::new(output);
    zorn_codegen_c::ensure_distinct_output(output, &inputs).map_err(pipeline::codegen_failure)?;
    time()?;

    let derivation = apply::derive_with_migrations(ctx, &checked.base, &edited, &blocks,
        "<derived-patch>", diff::ceiling(&edited), None)?;
    let source = derivation.verified.source.as_bytes();
    if source.len() as u64 > LOCAL_STORAGE_BYTES {
        return Err(local_limit("storage", LOCAL_STORAGE_BYTES));
    }
    let metadata = PatchMetadata {
        format: PATCH_FORMAT.into(),
        base_commit: checked.commit_id,
        base_ir_hash: checked.base.ir_hash.parse().map_err(Failure::internal)?,
        patch: Artifact::of(source),
        nonce,
    };
    let success = params(&metadata, ctx.json)?;
    time()?;
    let (staging, path, mut file) = private_output(output)?;
    file.write_all(source).and_then(|_| file.sync_all())
        .map_err(|e| local_file_error(output, "stage", &e))?;
    time()?;
    zorn_codegen_c::ensure_distinct_output(output, &inputs).map_err(pipeline::codegen_failure)?;
    publish(&path, output)?;
    drop(staging);
    Ok(success)
}

/// Stage on the destination filesystem, with a private file and an RAII cleanup guard.
pub(super) fn private_output(output: &Path) -> Result<(Scratch, PathBuf, File), Failure> {
    let parent = output.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let staging = Scratch::in_dir("handoff", parent)?;
    let path = staging.0.join("artifact");
    let file = File::options().read(true).write(true).create_new(true).mode(0o600)
        .open(&path).map_err(|e| local_file_error(output, "stage", &e))?;
    Ok((staging, path, file))
}

pub(super) fn publish(staged: &Path, output: &Path) -> Result<(), Failure> {
    if let Ok(metadata) = fs::metadata(output) && !metadata.is_file() {
        return Err(Failure::io(output, "publish", &io::Error::other("expected a regular destination file")));
    }
    fs::rename(staged, output).map_err(|e| local_file_error(output, "publish", &e))
}

pub(super) fn local_file_error(path: &Path, action: &str, e: &io::Error) -> Failure {
    if e.kind() == io::ErrorKind::FileTooLarge || matches!(e.raw_os_error(), Some(libc::ENOSPC | libc::EDQUOT | libc::EFBIG)) {
        local_limit("storage", LOCAL_STORAGE_BYTES)
    } else {
        Failure::io(path, action, e)
    }
}
