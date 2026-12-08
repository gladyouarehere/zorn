//! `zorn pause <target>`: stop stepping.

use serde_json::{Value, json};

use super::{Command, simple, summary};
use crate::args::{Args, Spec};
use crate::output::{Ctx, Outcome};

pub const COMMAND: Command = Command {
    name: "pause",
    summary: "stop stepping (single-step with `tick`)",
    spec: Spec { usage: "zorn pause <target>", valued: &[], flags: &[], positional: (1, 1) },
    run,
};

fn human(v: &Value) -> String { summary(v, &["status", "tick"]) }

fn run(ctx: &mut Ctx, args: &Args) -> Outcome { simple(ctx, args, "pause", json!({}), human) }
