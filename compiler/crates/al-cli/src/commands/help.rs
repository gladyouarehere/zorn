//! `agentlang help`: the command list.

use serde_json::json;

use super::{COMMANDS, Command};
use crate::args::{Args, Spec};
use crate::output::{Ctx, Failure, Outcome, Success};

pub const COMMAND: Command = Command {
    name: "help",
    summary: "list the commands",
    spec: Spec { usage: "agentlang help [<command>]", valued: &[], flags: &[], positional: (0, 1) },
    run,
};

fn run(_ctx: &mut Ctx, args: &Args) -> Outcome {
    if let Some(name) = args.pos.first() {
        let command = super::find(name).ok_or_else(|| Failure::usage(format!("unknown command {name:?}"), COMMAND.spec.usage))?;
        let spec = &command.spec;
        let result = json!({"name": command.name, "usage": spec.usage, "summary": command.summary,
            "options": spec.valued, "flags": spec.flags, "positional": [spec.positional.0, spec.positional.1]});
        let human = format!("{}\n\n{}", spec.usage, command.summary);
        return Ok(Success::with_human(result, human));
    }
    let list: Vec<_> = COMMANDS.iter().map(|c| json!({"name": c.name, "usage": c.spec.usage, "summary": c.summary})).collect();
    let mut human = String::from("agentlang [--json] [--socket-dir DIR] <command> ...\n\n");
    for c in COMMANDS { human.push_str(&format!("  {:<70} {}\n", c.spec.usage, c.summary)); }
    human.push_str("\nA <target> is a cell name, <name>-<pid>, a pid, or a socket path.\n");
    Ok(Success::with_human(json!({"commands": list}), human))
}
