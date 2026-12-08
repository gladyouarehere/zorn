//! `zorn stop <target>`: graceful shutdown; returns once the process is gone.

use std::time::{Duration, Instant};

use serde_json::json;

use super::{Command, connect};
use crate::args::{Args, Spec};
use crate::output::{Ctx, Outcome, Success};
use crate::target::pid_alive;

pub const COMMAND: Command = Command {
    name: "stop",
    summary: "graceful stop (final checkpoint, destroy, remove socket and sidecar)",
    spec: Spec { usage: "zorn stop <target>", valued: &[], flags: &[], positional: (1, 1) },
    run,
};

fn run(ctx: &mut Ctx, args: &Args) -> Outcome {
    let (process, mut client) = connect(ctx, args)?;
    client.call("shutdown", json!({}))?;
    drop(client);
    // The reply precedes the end of the shutdown; wait until the socket and the process are gone.
    let deadline = Instant::now() + Duration::from_secs(10);
    let gone = || !process.socket.exists() && (process.pid == 0 || !pid_alive(process.pid));
    while !gone() && Instant::now() < deadline { std::thread::sleep(Duration::from_millis(10)); }
    let stopped = gone();
    let result = json!({"pid": process.pid, "cell_name": process.cell_name, "stopped": stopped});
    let human = if stopped { format!("stopped {}", process.id()) } else { format!("{} is shutting down", process.id()) };
    Ok(Success::with_human(result, human))
}
