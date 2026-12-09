//! `zorn check`: parse, lower and verify; report every diagnostic.

use zorn_syntax::FileKind;
use zorn_syntax::diag::Severity;
use serde_json::json;

use super::Command;
use crate::args::{Args, Spec};
use crate::output::{Ctx, Failure, Outcome, Success};
use crate::pipeline;

pub const COMMAND: Command = Command {
    name: "check",
    summary: "full static verification of a program (a patch file is parsed; verify it against a process with `verify`)",
    spec: Spec { usage: "zorn check <file.zorn | project.zornproj>", valued: &[], flags: &[], positional: (1, 1) },
    run,
};

fn run(ctx: &mut Ctx, args: &Args) -> Outcome {
    let path = &args.pos[0];
    let (ast, native) = pipeline::parse_build_input(ctx, path, None)?;
    let warnings = |ctx: &Ctx| ctx.diagnostics.iter().filter(|d| d.severity == Severity::Warning).count();
    if let FileKind::Patch(p) = &ast.kind {
        let result = json!({"file": path, "kind": "patch", "cell_name": p.kind.name, "base": p.kind.base,
            "errors": 0, "warnings": warnings(ctx)});
        let human = format!("{path}: patch for cell {} parses (verify it against a running process with `zorn verify`)", p.kind.name);
        return Ok(Success::with_human(result, human));
    }
    let (ir, _) = pipeline::check_build_input(ctx, ast, native.as_ref())?;
    let fin = pipeline::finalize(&ir)?;
    if ctx.has_errors() { return Err(Failure::diagnostics(&ctx.diagnostics)); }
    let w = warnings(ctx);
    let result = json!({"file": path, "kind": "program", "cell_name": fin.manifest.cell_name, "ir_hash": fin.ir_hash,
        "state_type": fin.manifest.state_type, "state_type_hash": fin.manifest.state_type_hash, "caps": fin.manifest.caps,
        "errors": 0, "warnings": w});
    let human = format!("{path}: ok, cell {} #{}{}", fin.manifest.cell_name, fin.ir_hash,
        if w > 0 { format!(" ({w} warning{})", if w == 1 { "" } else { "s" }) } else { String::new() });
    Ok(Success::with_human(result, human))
}
