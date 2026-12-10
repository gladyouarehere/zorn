//! `zorn configure <target> --tick-ms N`: change the scheduler period of a live cell.

use serde_json::{Value, json};

use super::{Command, simple, summary};
use crate::args::{Args, Spec};
use crate::output::{Ctx, Failure, Outcome};

pub const COMMAND: Command = Command {
    name: "configure",
    summary: "change the scheduler period of a live cell",
    spec: Spec { usage: "zorn configure <target> --tick-ms N", valued: &["--tick-ms"], flags: &[], positional: (1, 1) },
    run,
};

fn human(v: &Value) -> String { summary(v, &["tick_ms"]) }

fn run(ctx: &mut Ctx, args: &Args) -> Outcome {
    let raw = args.get("--tick-ms").ok_or_else(|| Failure::usage("--tick-ms is required", args.usage))?;
    // The same bound and spelling as `zorn-host --tick-ms` (DESIGN.md §8.3): a positive u32.
    let tick_ms = raw.bytes().all(|b| b.is_ascii_digit()).then(|| raw.parse::<u32>().ok()).flatten()
        .filter(|n| *n != 0)
        .ok_or_else(|| Failure::usage(format!("--tick-ms needs an integer from 1 to {}, not {raw:?}", u32::MAX), args.usage))?;
    simple(ctx, args, "configure", json!({"tick_ms": tick_ms}), human)
}
