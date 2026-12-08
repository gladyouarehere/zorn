//! `zorn resume <target>`: leave the parked state (after re-checking invariants) or the paused state.

use serde_json::{Value, json};

use super::{Command, simple, summary};
use crate::args::{Args, Spec};
use crate::output::{Ctx, Outcome};

pub const COMMAND: Command = Command {
    name: "resume",
    summary: "leave the parked or paused state",
    spec: Spec { usage: "zorn resume <target>", valued: &[], flags: &[], positional: (1, 1) },
    run,
};

fn human(v: &Value) -> String { summary(v, &["status"]) }

fn run(ctx: &mut Ctx, args: &Args) -> Outcome { simple(ctx, args, "resume", json!({}), human) }
