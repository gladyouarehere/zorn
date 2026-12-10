//! One module per subcommand, registered in [`COMMANDS`] with one line per command.

use serde_json::Value;

use crate::args::{Args, Spec};
use crate::client::Client;
use crate::output::{Ctx, Outcome, Success};
use crate::target::{Process, resolve};

mod apply;
mod build;
mod call;
mod check;
mod checkpoint;
mod configure;
mod diff;
mod explain;
mod fmt;
mod help;
mod history;
mod inspect;
mod interrupt;
mod ir;
mod list;
mod managed;
mod pack;
mod package;
mod patch;
mod prepare;
mod prepare_base;
mod query;
mod repl;
mod pause;
mod resume;
mod rollback;
mod run;
mod source;
mod state;
mod stop;
mod store;
mod tick;
mod unit;
mod verify;

/// A subcommand: its name, its options, and its implementation.
pub struct Command {
    pub name: &'static str,
    pub summary: &'static str,
    pub spec: Spec,
    pub run: fn(&mut Ctx, &Args) -> Outcome,
}

pub const COMMANDS: &[&Command] = &[
    &check::COMMAND,
    &fmt::COMMAND,
    &pack::COMMAND,
    &ir::COMMAND,
    &build::COMMAND,
    &package::COMMAND,
    &explain::COMMAND,
    &run::COMMAND,
    &list::COMMAND,
    &managed::MANAGED,
    &managed::OPERATOR,
    &inspect::COMMAND,
    &source::COMMAND,
    &query::COMMAND,
    &state::COMMAND,
    &unit::EVAL,
    &unit::EXEC,
    &call::COMMAND,
    &repl::COMMAND,
    &verify::COMMAND,
    &patch::COMMAND,
    &apply::COMMAND,
    &diff::COMMAND,
    &prepare::COMMAND,
    &rollback::COMMAND,
    &resume::COMMAND,
    &pause::COMMAND,
    &configure::COMMAND,
    &tick::COMMAND,
    &interrupt::COMMAND,
    &history::COMMAND,
    &checkpoint::COMMAND,
    &store::COMMAND,
    &stop::COMMAND,
    &help::COMMAND,
];

pub fn find(name: &str) -> Option<&'static Command> {
    COMMANDS.iter().copied().find(|c| c.name == name)
}

/// Resolves the target named by the first positional argument and connects to it.
pub fn connect(ctx: &Ctx, args: &Args) -> Result<(Process, Client), crate::output::Failure> {
    let process = resolve(ctx, &args.pos[0])?;
    let client = Client::to(&process)?;
    Ok((process, client))
}

/// A process command that sends one request and reports its result.
pub fn simple(ctx: &Ctx, args: &Args, method: &str, params: Value, human: fn(&Value) -> String) -> Outcome {
    let (_, mut client) = connect(ctx, args)?;
    let result = client.call(method, params)?;
    let text = human(&result);
    Ok(Success::with_human(result, text))
}

/// `key: value` lines for the scalar fields of a result object.
pub fn summary(v: &Value, keys: &[&str]) -> String {
    keys.iter().filter_map(|k| v.get(*k).map(|x| format!("{k}: {}", scalar(x)))).collect::<Vec<_>>().join("\n")
}

pub fn scalar(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}
