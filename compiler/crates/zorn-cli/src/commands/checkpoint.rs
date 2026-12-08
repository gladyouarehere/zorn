//! `zorn checkpoint <target>`: write a durable checkpoint of the live state now (DESIGN.md §7.8).

use serde_json::{Value, json};

use super::{Command, scalar, simple};
use crate::args::{Args, Spec};
use crate::output::{Ctx, Outcome};

pub const COMMAND: Command = Command {
    name: "checkpoint",
    summary: "write a durable checkpoint of the live state now",
    spec: Spec { usage: "zorn checkpoint <target>", valued: &[], flags: &[], positional: (1, 1) },
    run,
};

fn human(v: &Value) -> String {
    format!("checkpoint {} ({} bytes, tick {})", scalar(&v["path"]), scalar(&v["bytes"]), scalar(&v["tick"]))
}

fn run(ctx: &mut Ctx, args: &Args) -> Outcome { simple(ctx, args, "checkpoint", json!({}), human) }
