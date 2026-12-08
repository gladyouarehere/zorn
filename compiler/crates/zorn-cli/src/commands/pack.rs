//! Emit the canonical source of a checked local project, without a build or host.

use serde_json::{Value, json};

use super::Command;
use crate::args::{Args, Spec};
use crate::output::{Ctx, Failure, Outcome, Success};
use crate::pipeline;

pub const COMMAND: Command = Command {
    name: "pack",
    summary: "check a multi-file project and emit its canonical .zorn source",
    spec: Spec { usage: "zorn pack <project.zornproj>", valued: &[], flags: &[], positional: (1, 1) },
    run,
};

fn run(ctx: &mut Ctx, args: &Args) -> Outcome {
    let path = &args.pos[0];
    if !pipeline::is_project(path) { return Err(Failure::usage("pack requires an explicit .zornproj", args.usage)); }
    let ir = pipeline::check_file(ctx, path)?;
    if !ctx.json { return Ok(Success::verbatim(Value::Null, zorn_syntax::fmt_program(&ir.ast))); }
    let fin = pipeline::finalize(&ir)?;
    let mut result = json!({"ir_hash": fin.ir_hash});
    result["text"] = fin.source.into();
    Ok(Success { result, human: None, verbatim: false, kept: Vec::new(), exit: crate::output::EXIT_OK })
}
