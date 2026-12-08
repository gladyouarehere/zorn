//! `zorn list`: discover running processes; reap sidecars of dead ones.

use serde_json::{Value, json};

use super::Command;
use crate::args::{Args, Spec};
use crate::output::{Ctx, Outcome, Success};
use crate::target::scan;

pub const COMMAND: Command = Command {
    name: "list",
    summary: "discover running processes",
    spec: Spec { usage: "zorn list", valued: &[], flags: &[], positional: (0, 0) },
    run,
};

fn run(ctx: &mut Ctx, _args: &Args) -> Outcome {
    let scan = scan(ctx)?;
    let processes: Vec<Value> = scan.live.iter().map(|p| p.to_json()).collect();
    let mut human = if scan.live.is_empty() { format!("no running processes in {}", scan.dir.display()) } else {
        scan.live.iter().map(|p| format!("{:<24} pid {:<8} {}", p.cell_name, p.pid, p.socket.display())).collect::<Vec<_>>().join("\n")
    };
    if !scan.reaped.is_empty() { human.push_str(&format!("\n(removed {} stale sidecar(s))", scan.reaped.len())); }
    Ok(Success::with_human(json!({"runtime_dir": scan.dir, "processes": processes, "reaped": scan.reaped}), human))
}
