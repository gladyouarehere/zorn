//! `zorn ir`: the canonical IR with all hashes.

use serde_json::{Value, json};

use super::Command;
use crate::args::{Args, Spec};
use crate::output::{Ctx, Failure, Outcome, Success};
use crate::pipeline;

pub const COMMAND: Command = Command {
    name: "ir",
    summary: "canonical IR and hashes",
    spec: Spec { usage: "zorn ir <file.zorn | project.zornproj> [--pseudocode]", valued: &[], flags: &["--pseudocode"], positional: (1, 1) },
    run,
};

fn run(ctx: &mut Ctx, args: &Args) -> Outcome {
    let ir = pipeline::check_file(ctx, &args.pos[0])?;
    let fin = pipeline::finalize(&ir)?;
    let mut result = Value::Null;
    if ctx.json {
        let manifest = serde_json::to_value(&fin.manifest).map_err(|e| Failure::internal(format!("manifest: {e}")))?;
        let types: serde_json::Map<String, Value> = ir.types.iter().map(|(n, t)| (n.clone(), json!(t.type_hash))).collect();
        result = json!({"file": args.pos[0], "cell_name": fin.manifest.cell_name, "ir_hash": fin.ir_hash,
            "state_type": fin.manifest.state_type, "state_type_hash": fin.manifest.state_type_hash,
            "type_hashes": types, "fn_body_hashes": fin.fn_body_hashes, "manifest": manifest});
        result["ir"] = zorn_ir::parse_json(&fin.ir_json).map_err(|e| Failure::internal(format!("ir.json: {e}")))?;
    }
    if args.has("--pseudocode") {
        let text = format!("// cell {} #{}\n{}", fin.manifest.cell_name, fin.ir_hash, zorn_ir::render_pseudocode(&ir));
        if ctx.json { result["pseudocode"] = json!(text); }
        return Ok(Success::with_human(result, text));
    }
    // Text mode prints the canonical bytes alone, so `sha256(stdout) == ir_hash` (DESIGN.md §3).
    let text = String::from_utf8(fin.ir_json).map_err(|e| Failure::internal(format!("ir.json: {e}")))?;
    Ok(Success::verbatim(result, text))
}
