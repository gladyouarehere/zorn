//! `zorn interrupt <target>`: request `TRAP_INTERRUPT` at the next safepoint.

use serde_json::{Value, json};

use super::{Command, simple, summary};
use crate::args::{Args, Spec};
use crate::output::{Ctx, Outcome};

pub const COMMAND: Command = Command {
    name: "interrupt",
    summary: "stop a running entry at its next safepoint (TRAP_INTERRUPT)",
    spec: Spec { usage: "zorn interrupt <target>", valued: &[], flags: &[], positional: (1, 1) },
    run,
};

fn human(v: &Value) -> String { summary(v, &["interrupted"]) }

fn run(ctx: &mut Ctx, args: &Args) -> Outcome { simple(ctx, args, "interrupt", json!({}), human) }
