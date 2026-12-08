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
    let src = if args.has("--write") {
        // Read and replace the same resolved file, not the symlink naming it.
        let target = std::fs::canonicalize(path).map_err(|e| Failure::io(path, "resolve", &e))?;
        pipeline::read_source_at(ctx, path, target)?
    } else {
        pipeline::read_source(ctx, path)?
    };
    let ast = pipeline::parse(ctx, &src)?;
    let formatted = zorn_syntax::fmt_program(&ast);
    let canonical = formatted.as_bytes() == src.bytes.as_slice();
    if args.has("--check") {
        if !canonical {
            return Err(Failure::new(EXIT_DIAGNOSTICS, "E_FMT_DIFF", format!("{path} is not canonically formatted"),
                json!({"file": path, "fix": format!("zorn fmt --write {path}")})));
        }
        return Ok(Success::with_human(json!({"file": path, "canonical": true}), format!("{path}: canonical")));
    }
    if args.has("--write") {
        if !canonical {
            zorn_codegen_c::write_atomic(&src.path, formatted.as_bytes()).map_err(|e| Failure::io(path, "write", &e))?;
        }
        return Ok(Success::with_human(json!({"file": path, "changed": !canonical}),
            format!("{path}: {}", if canonical { "already canonical" } else { "formatted" })));
    }
    let result = json!({"file": path, "canonical": canonical, "text": formatted});
    Ok(Success::with_human(result, formatted))
}
