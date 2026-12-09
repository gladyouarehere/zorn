//! `zorn doc`: the installed language guide by example and the API reference (DESIGN.md §8.3).
//! Everything is compiled into the binary (`zorn_cli::doc`), so it answers from any directory.

use serde_json::json;
use zorn_cli::doc::{self, Request};

use super::Command;
use crate::args::{Args, Spec};
use crate::output::{Ctx, Failure, Outcome, Success};

pub const COMMAND: Command = Command {
    name: "doc",
    summary: "the language guide by example and the reference of types, functions and examples (start here)",
    spec: Spec {
        usage: "zorn doc [<topic> | topics | types [<filter>] | functions [<filter>] | examples [<topic>]]",
        valued: &[],
        flags: &[],
        positional: (0, 2),
    },
    run,
};

/// The longer text of `zorn help doc`.
pub const HELP: &str = "\
zorn doc                       the whole guide: every topic with its rules and checked examples
zorn doc <topic>               one topic; also a common term (loop, variable, borrow, ffi, callback),
                               a built-in or library function name, a type, or a diagnostic code
zorn doc topics                the topic list
zorn doc types [<filter>]      types with size, range, ownership and restrictions
zorn doc functions [<filter>]  built-ins, standard library and platform imports: modes, types,
                               result, caps and restrictions; an exact name sorts first
zorn doc examples [<topic>]    the guide's examples, each labelled ordinary program, cell, patch
                               or trusted binding, with the commands that reproduce it

Exit status 0 with an answer; 2 (E_USAGE, reason no_match) when nothing matches, with the
nearest topics, functions and types in details.suggestions and commands to try in
details.commands. With --json the result has a `kind` (guide, topic, topics, types, functions,
examples) and stable topic and example ids.";

fn run(_ctx: &mut Ctx, args: &Args) -> Outcome {
    let words: Vec<&str> = args.pos.iter().map(String::as_str).collect();
    let joined = words.join(" ");
    let request = match words.as_slice() {
        [] => Request::Guide,
        ["topics"] => Request::Topics,
        ["topics", _] => return Err(Failure::usage("`zorn doc topics` takes no argument", args.usage)
            .with_detail("reason", json!("usage"))),
        ["types", rest @ ..] => Request::Types(rest.first().copied()),
        ["functions", rest @ ..] => Request::Functions(rest.first().copied()),
        ["examples", rest @ ..] => Request::Examples(rest.first().copied()),
        _ => Request::Lookup(&joined),
    };
    match doc::answer(&request) {
        Ok(page) => Ok(Success::with_human(page.json, page.human)),
        Err(miss) => Err(Failure::usage(miss.message, args.usage)
            .with_detail("reason", json!("no_match"))
            .with_detail("query", json!(miss.query))
            .with_detail("suggestions", miss.suggestions)
            .with_detail("commands", json!(miss.commands))),
    }
}
