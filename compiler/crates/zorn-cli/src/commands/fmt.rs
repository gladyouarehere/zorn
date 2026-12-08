//! `zorn fmt <file.zorn> [--check | --write]`: the canonical lossless formatter.

use serde_json::json;

use super::Command;
use crate::args::{Args, Spec};
use crate::output::{Ctx, EXIT_DIAGNOSTICS, Failure, Outcome, Success};
use crate::pipeline;

pub const COMMAND: Command = Command {
    name: "fmt",
    summary: "canonical lossless formatter",
    spec: Spec { usage: "zorn fmt <file.zorn> [--check | --write]", valued: &[], flags: &["--check", "--write"], positional: (1, 1) },
    run,
};

fn run(ctx: &mut Ctx, args: &Args) -> Outcome {
    if args.has("--check") && args.has("--write") {
        return Err(Failure::usage("--check and --write exclude each other", args.usage));
    }
    let path = &args.pos[0];
    let (src, metadata) = if args.has("--write") {
        // Read and replace the same resolved file, not the symlink naming it.
        let target = std::fs::canonicalize(path).map_err(|e| Failure::io(path, "resolve", &e))?;
        let metadata = std::fs::metadata(&target).map_err(|e| Failure::io(path, "read", &e))?;
        (pipeline::read_source_at(ctx, path, target)?, Some(metadata))
    } else {
        (pipeline::read_source(ctx, path)?, None)
    };
    let ast = pipeline::parse(ctx, &src)?;
    let formatted = zorn_syntax::fmt_program(&ast);
    let canonical = formatted.as_bytes() == src.bytes.as_slice();
    if args.has("--check") {
        if !canonical {
            let edit = replacement(&src.text, &formatted);
            return Err(Failure::new(EXIT_DIAGNOSTICS, "E_FMT_DIFF", format!("{path} is not canonically formatted"),
                json!({"file": path, "canonical": false, "edits": [edit], "fix": format!("zorn fmt --write {path}")})));
        }
        return Ok(Success::with_human(json!({"file": path, "canonical": true, "edits": []}), format!("{path}: canonical")));
    }
    if args.has("--write") {
        if !canonical {
            let result = match metadata.as_ref().filter(|m| m.is_file()) {
                Some(metadata) => zorn_codegen_c::write_atomic_checked(&src.path, formatted.as_bytes(), &src.bytes, metadata),
                None => zorn_codegen_c::write_atomic(&src.path, formatted.as_bytes()),
            };
            result.map_err(|e| Failure::io(path, "write", &e))?;
        }
        return Ok(Success::with_human(json!({"file": path, "changed": !canonical}),
            format!("{path}: {}", if canonical { "already canonical" } else { "formatted" })));
    }
    let result = json!({"file": path, "canonical": canonical, "text": formatted});
    Ok(Success::verbatim(result, formatted))
}

/// A single minimal contiguous replacement, with half-open UTF-8 byte offsets in the input.
fn replacement(source: &str, formatted: &str) -> serde_json::Value {
    let prefix: usize = source.chars().zip(formatted.chars())
        .take_while(|(left, right)| left == right).map(|(ch, _)| ch.len_utf8()).sum();
    let suffix: usize = source[prefix..].chars().rev().zip(formatted[prefix..].chars().rev())
        .take_while(|(left, right)| left == right).map(|(ch, _)| ch.len_utf8()).sum();
    json!({"start": prefix, "end": source.len() - suffix,
        "replacement": &formatted[prefix..formatted.len() - suffix]})
}
