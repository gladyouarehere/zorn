//! `zorn inspect <target> [--brief]`.

use serde_json::{Value, json};

use super::{Command, simple, summary};
use crate::args::{Args, Spec};
use crate::output::{Ctx, Outcome};

pub const COMMAND: Command = Command {
    name: "inspect",
    summary: "status, generation, hashes, timing, memory, caps, faults and history summary",
    spec: Spec { usage: "zorn inspect <target> [--brief]", valued: &[], flags: &["--brief"], positional: (1, 1) },
    run,
};

fn human(v: &Value) -> String {
    let mut text = summary(v, &["cell_name", "status", "generation", "ir_hash", "state_type", "state_type_hash", "tick", "tainted"]);
    if let Some(caps) = v.get("caps") { text.push_str(&format!("\ncaps: declared {} granted {}", caps["declared"], caps["granted"])); }
    if let Some(f) = v.get("last_fault").filter(|f| !f.is_null()) { text.push_str(&format!("\nlast_fault: {f}")); }
    text
}

fn run(ctx: &mut Ctx, args: &Args) -> Outcome {
    simple(ctx, args, "inspect", json!({"brief": args.has("--brief")}), human)
}
