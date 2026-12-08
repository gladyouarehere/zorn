//! `zorn tick <target> [N]`: run N steps of a paused cell.

use serde_json::{Value, json};

use super::{Command, simple, summary};
use crate::args::{Args, Spec};
use crate::output::{Ctx, Failure, Outcome};

pub const COMMAND: Command = Command {
    name: "tick",
    summary: "single-step a paused cell",
    spec: Spec { usage: "zorn tick <target> [N]", valued: &[], flags: &[], positional: (1, 2) },
    run,
};

fn human(v: &Value) -> String { summary(v, &["ticks_run", "tick", "status"]) }

fn run(ctx: &mut Ctx, args: &Args) -> Outcome {
    let count = args.pos_u64(1, "N")?.unwrap_or(1);
    if count == 0 { return Err(Failure::usage("N must be at least 1", args.usage)); }
    simple(ctx, args, "tick", json!({"count": count}), human)
}
