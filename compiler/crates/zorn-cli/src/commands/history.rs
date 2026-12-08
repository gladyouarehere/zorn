//! `zorn history <target>`: the ordered generation history.

use serde_json::{Value, json};

use super::{Command, simple};
use crate::args::{Args, Spec};
use crate::output::{Ctx, Outcome};

pub const COMMAND: Command = Command {
    name: "history",
    summary: "ordered generation history",
    spec: Spec { usage: "zorn history <target>", valued: &[], flags: &[], positional: (1, 1) },
    run,
};

fn human(v: &Value) -> String {
    match v["entries"].as_array() {
        Some(entries) if !entries.is_empty() => entries.iter().map(|e| e.to_string()).collect::<Vec<_>>().join("\n"),
        _ => "no history entries".into(),
    }
}

fn run(ctx: &mut Ctx, args: &Args) -> Outcome { simple(ctx, args, "history", json!({}), human) }
