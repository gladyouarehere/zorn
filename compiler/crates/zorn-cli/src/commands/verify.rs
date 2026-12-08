//! `zorn verify <target> <patch.zorn> [--grant caps]`: dry-run a patch against the live
//! program. Nothing in the running process changes.

use serde_json::{Value, json};

use super::{Command, connect};
use crate::args::{Args, Spec};
use crate::output::{Ctx, Outcome, Success};
use crate::pipeline;

pub const COMMAND: Command = Command {
    name: "verify",
    summary: "dry-run a patch against the live program",
    spec: Spec { usage: "zorn verify <target> <patch.zorn> [--grant caps]", valued: &["--grant"], flags: &[], positional: (2, 2) },
    run,
};


pub fn human(v: &Value) -> String {
    format!("patch verifies: {} #{} → #{}{}", v["cell_name"].as_str().unwrap_or(""), v["base_ir_hash"].as_str().unwrap_or(""),
        v["ir_hash"].as_str().unwrap_or(""), if v["migrates"] == json!(true) { " (migrates state)" } else { "" })
}

fn run(ctx: &mut Ctx, args: &Args) -> Outcome {
    let (_, mut client) = connect(ctx, args)?;
    let live = zorn_cli::parameterized_call::fetch_live(&mut client)?;
    drop(client);
    let verified = pipeline::verify(ctx, &live, &args.pos[1], &args.list("--grant"))?;
    let mut result = pipeline::verified_facts(&verified, &live);
    result["generation"] = live.generation.clone();
    let text = human(&result);
    Ok(Success::with_human(result, text))
}
