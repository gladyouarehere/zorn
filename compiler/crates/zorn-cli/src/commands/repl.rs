//! `zorn repl <target> [program]`: one interactive session over the live commands
//! (DESIGN.md §8.6.1). Every line runs exactly as the standalone command it names, against the
//! socket resolved once at attach; edits use the session's exact base.
use std::io::{BufRead, IsTerminal, Write};
use std::panic::{self, AssertUnwindSafe};
use std::path::Path;

use serde_json::value::RawValue;
use serde_json::{Map, Value, json};

use super::{Command, apply, call, history, inspect, pause, resume, source, state, tick, unit};
use crate::args::{Args, Spec};
use crate::client::Client;
use crate::output::{self, Ctx, EXIT_DIAGNOSTICS, EXIT_USAGE, Failure, Outcome, Success};
use crate::pipeline;
use crate::target::resolve;

pub const COMMAND: Command = Command {
    name: "repl",
    summary: "interactive session: inspect, evaluate, call and edit a running program",
    spec: Spec { usage: "zorn repl <target> [program.zorn | project.zornproj]", valued: &[], flags: &[], positional: (1, 2) },
    run,
};

const SESSION_USAGE: &str = ":help lists the session commands";

/// The session commands, as `:help` lists them.
const HELP: &[(&str, &str)] = &[
    ("<expr>", "evaluate a pure expression against the live state (eval)"),
    (":eval <expr>", "the same, explicitly"),
    (":exec [--returns T] <stmts>", "run a verified state transaction (exec)"),
    (":call <fn> [json-args...]", "invoke an entry with typed JSON arguments (call)"),
    (":state [path] [--limit N] [--offset N] [--depth N]", "typed JSON of the live state or a sub-value"),
    (":source", "the canonical source of the running generation"),
    (":source <file.zorn>", "write that source to a file and make it the session program and base"),
    (":apply [program] [--migrate FILE] [patch options]", "derive, verify and submit an edit against the session base"),
    (":inspect | :history", "status and generation history"),
    (":tick [N] | :pause | :resume", "step, pause or resume the cell"),
    (":help", "this list"),
    (":quit", "end the session (also :exit, :q or end of input)"),
];

struct Session {
    json: bool,
    /// The socket resolved at attach; every line addresses this process.
    socket: String,
    cell_name: String,
    /// The program file `:apply` uses when it names none.
    program: Option<String>,
    /// The `ir_hash` that the session program is known to match (`apply --base`).
    base: String,
    /// One §8.3 envelope per input line (JSON mode).
    entries: Vec<String>,
    lines: usize,
    failed: usize,
}

fn run(ctx: &mut Ctx, args: &Args) -> Outcome {
    let process = resolve(ctx, &args.pos[0])?;
    let live = Client::to(&process)?.call("inspect", json!({"brief": true}))?;
    let ir_hash = live["ir_hash"].as_str().unwrap_or_default().to_string();
    let cell_name = live["cell_name"].as_str().unwrap_or(&process.cell_name).to_string();
    let program = args.pos.get(1).cloned();
    if let Some(path) = &program {
        // The file the author edits must be the running program, or a derived patch would revert
        // whatever differs (DESIGN.md §8.6.1).
        let local = pipeline::finalize(&pipeline::check_file(ctx, path)?)?;
        if local.ir_hash != ir_hash {
            return Err(Failure::new(EXIT_DIAGNOSTICS, "E_PATCH_STALE_BASE",
                format!("{path} is not the running program (#{ir_hash}); attach without it and write the live source with `:source {path}`"),
                json!({"expected": ir_hash, "actual": local.ir_hash, "program": path})));
        }
    }
    let socket = process.socket.to_string_lossy().into_owned();
    let mut session = Session { json: ctx.json, socket, cell_name, program, base: ir_hash, entries: Vec::new(), lines: 0, failed: 0 };
    let interactive = !ctx.json && std::io::stdin().is_terminal();
    if !ctx.json {
        // Warnings about the program belong before the first prompt, not after the session.
        for d in std::mem::take(&mut ctx.diagnostics) { eprint!("{}", output::render_diagnostic(&d, ctx.sources.get(d.span.file.as_ref()))); }
        eprintln!("zorn: attached to {} (generation {}, #{}); :help lists commands, :quit ends the session",
            process.id(), live["generation"], session.base);
    }
    let stdin = std::io::stdin();
    let mut input = stdin.lock();
    let mut raw = Vec::new();
    loop {
        if interactive {
            eprint!("{}> ", session.cell_name);
            let _ = std::io::stderr().flush();
        }
        raw.clear();
        let n = input.read_until(b'\n', &mut raw).map_err(|e| Failure::io("<stdin>", "read", &e))?;
        if n == 0 {
            if interactive { eprintln!(); }
            break;
        }
        session.lines += 1;
        let line = match std::str::from_utf8(&raw) {
            Ok(text) => text.trim().to_string(),
            Err(_) => {
                let failure = Failure::new(EXIT_USAGE, "E_USAGE", "the input line is not valid UTF-8", json!({"usage": SESSION_USAGE}));
                session.report(&String::from_utf8_lossy(&raw), "repl", &Ctx::new(ctx.json, None), &Err(failure));
                continue;
            }
        };
        if line.is_empty() || line.starts_with("//") { continue; }
        let Some((name, line_ctx, outcome)) = session.dispatch(&line) else { break };
        session.report(&line, name, &line_ctx, &outcome);
    }
    let entries = format!("[{}]", session.entries.join(","));
    let parsed: Value = serde_json::from_str(&entries).unwrap_or(Value::Null);
    let result = json!({"cell_name": session.cell_name, "pid": process.pid, "socket": session.socket,
        "program": session.program, "base_ir_hash": session.base, "lines": session.lines,
        "failed": session.failed, "entries": parsed});
    let raw = RawValue::from_string(entries).ok();
    Ok(Success::with_human(result, "").keeping("entries", raw))
}

/// The first word and the rest, both trimmed.
fn split_word(text: &str) -> (&str, &str) {
    let text = text.trim_start();
    match text.find(char::is_whitespace) {
        Some(i) => (&text[..i], text[i..].trim()),
        None => (text, ""),
    }
}

/// `:call` arguments: a sequence of JSON values, so a string argument may contain spaces. Input
/// that is not such a sequence is split at whitespace and left to `call` to reject.
fn json_args(rest: &str) -> Vec<String> {
    let mut out = Vec::new();
    for value in serde_json::Deserializer::from_str(rest).into_iter::<&RawValue>() {
        match value {
            Ok(v) => out.push(v.get().to_string()),
            Err(_) => return rest.split_whitespace().map(String::from).collect(),
        }
    }
    out
}

fn usage(message: impl Into<String>) -> Failure { Failure::new(EXIT_USAGE, "E_USAGE", message, json!({"usage": SESSION_USAGE})) }

impl Session {
    /// Runs one line. `None` ends the session.
    fn dispatch(&mut self, line: &str) -> Option<(&'static str, Ctx, Outcome)> {
        let Some(command) = line.strip_prefix(':') else { return Some(self.text(&unit::EVAL, None, line)) };
        let (word, rest) = split_word(command);
        let words: Vec<String> = rest.split_whitespace().map(String::from).collect();
        Some(match word {
            "q" | "quit" | "exit" => return None,
            "h" | "help" => ("help", Ctx::new(self.json, None), Ok(help())),
            "eval" => self.text(&unit::EVAL, None, rest),
            "exec" => match rest.strip_prefix("--returns") {
                Some(r) if r.starts_with(char::is_whitespace) => {
                    let (ty, stmts) = split_word(r);
                    self.text(&unit::EXEC, Some(ty), stmts)
                }
                _ => self.text(&unit::EXEC, None, rest),
            },
            "call" => {
                let (entry, args) = split_word(rest);
                let mut argv = vec!["--".to_string()];
                if !entry.is_empty() { argv.push(entry.to_string()); }
                argv.extend(json_args(args));
                self.run(&call::COMMAND, argv)
            }
            "state" => {
                let mut argv = Vec::new();
                let mut words = words.into_iter().peekable();
                if let Some(path) = words.next_if(|w| !w.starts_with('-')) { argv.extend(["--path".into(), path]); }
                argv.extend(words);
                self.run(&state::COMMAND, argv)
            }
            "source" if words.len() == 1 && !words[0].starts_with('-') => self.write_source(&words[0]),
            "source" => self.run(&source::COMMAND, words),
            "apply" => return Some(self.apply(words)),
            "inspect" => self.run(&inspect::COMMAND, words),
            "history" => self.run(&history::COMMAND, words),
            "tick" => self.run(&tick::COMMAND, words),
            "pause" => self.run(&pause::COMMAND, words),
            "resume" => self.run(&resume::COMMAND, words),
            _ => ("repl", Ctx::new(self.json, None), Err(usage(format!("unknown session command :{word}; :help lists them")))),
        })
    }

    /// `eval` or `exec` of the source text `text`, which is never read as an option.
    fn text(&mut self, command: &'static Command, returns: Option<&str>, text: &str) -> (&'static str, Ctx, Outcome) {
        if text.is_empty() || text == "-" {
            return (command.name, Ctx::new(self.json, None), Err(usage(format!("{} needs source text", command.name))));
        }
        let mut argv = Vec::new();
        if let Some(ty) = returns { argv.extend(["--returns".to_string(), ty.to_string()]); }
        argv.extend(["--".to_string(), text.to_string()]);
        self.run(command, argv)
    }

    /// Runs `command` with the session socket as its target, as the standalone command would.
    fn run(&self, command: &'static Command, argv: Vec<String>) -> (&'static str, Ctx, Outcome) {
        let mut ctx = Ctx::new(self.json, None);
        let mut full = vec![self.socket.clone()];
        full.extend(argv);
        let outcome = panic::catch_unwind(AssertUnwindSafe(|| {
            let args = command.spec.parse(&full)?;
            (command.run)(&mut ctx, &args)
        })).unwrap_or_else(|_| Err(Failure::internal(format!("internal error in {}", command.name))));
        (command.name, ctx, outcome)
    }

    /// `:apply [program] [options]`: `apply --base` with the session base. A commit makes the
    /// applied file the session program and its `ir_hash` the new base.
    fn apply(&mut self, mut words: Vec<String>) -> (&'static str, Ctx, Outcome) {
        let name = apply::COMMAND.name;
        if let Some(w) = words.iter().find(|w| w.split('=').next().is_some_and(|o| o == "--base" || o == "--assume-current")) {
            return (name, Ctx::new(self.json, None), Err(usage(format!("{w}: the session supplies the base (#{})", self.base))));
        }
        let program = match words.first() {
            Some(w) if !w.starts_with('-') => words.remove(0),
            _ => match &self.program {
                Some(p) => p.clone(),
                None => return (name, Ctx::new(self.json, None),
                    Err(usage("name the edited program: :apply <program.zorn>, or start the session with it"))),
            },
        };
        let mut argv = vec![program.clone(), "--base".into(), self.base.clone()];
        argv.extend(words);
        let (name, ctx, outcome) = self.run(&apply::COMMAND, argv);
        if let Ok(s) = &outcome && s.result.get("new_gen").is_some() && let Some(hash) = s.result["ir_hash"].as_str() {
            self.base = hash.to_string();
            self.program = Some(program);
        }
        (name, ctx, outcome)
    }

    /// `:source FILE`: the running source and its `ir_hash` come from one reply, so the file is an
    /// exact base for the next `:apply`.
    fn write_source(&mut self, path: &str) -> (&'static str, Ctx, Outcome) {
        let ctx = Ctx::new(self.json, None);
        let outcome = (|| {
            if pipeline::is_project(path) {
                return Err(usage(format!("{path}: :source writes one .zorn file, not a project manifest")));
            }
            let process = resolve(&ctx, &self.socket)?;
            let reply = Client::to(&process)?.call("source", json!({"format": "zorn"}))?;
            let (Some(text), Some(hash)) = (reply["text"].as_str(), reply["ir_hash"].as_str()) else {
                return Err(Failure::internal("the source reply has no text or ir_hash"));
            };
            zorn_codegen_c::write_atomic(Path::new(path), text.as_bytes()).map_err(|e| Failure::io(path, "write", &e))?;
            self.base = hash.to_string();
            self.program = Some(path.to_string());
            let human = format!("wrote the running source (#{hash}) to {path}; :apply uses it");
            Ok(Success::with_human(json!({"program": path, "ir_hash": hash, "written": true}), human))
        })();
        (source::COMMAND.name, ctx, outcome)
    }

    /// Text mode prints the line's outcome as the standalone command does; JSON mode keeps its
    /// envelope, tagged with the line number and input, for the session's single envelope.
    fn report(&mut self, line: &str, name: &str, ctx: &Ctx, outcome: &Outcome) {
        if outcome.is_err() { self.failed += 1; }
        if self.json {
            let mut extra = Map::new();
            extra.insert("line".into(), json!(self.lines));
            extra.insert("input".into(), json!(line.trim_end_matches(['\n', '\r'])));
            self.entries.push(output::envelope_text(ctx, name, outcome, extra));
        } else {
            output::emit(ctx, name, outcome);
        }
    }
}

fn help() -> Success {
    let list: Vec<_> = HELP.iter().map(|(form, what)| json!({"form": form, "summary": what})).collect();
    let width = HELP.iter().map(|(form, _)| form.len()).max().unwrap_or(0);
    let human = HELP.iter().map(|(form, what)| format!("  {form:<width$}  {what}")).collect::<Vec<_>>().join("\n");
    Success::with_human(json!({"commands": list}), human)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_and_json_arguments() {
        assert_eq!(split_word("  call  add 5 "), ("call", "add 5"));
        assert_eq!(split_word("quit"), ("quit", ""));
        assert_eq!(json_args(r#"5 "a b" {"x": [1, 2]}"#), vec!["5", r#""a b""#, r#"{"x": [1, 2]}"#]);
        assert_eq!(json_args("five 6"), vec!["five", "6"]);
        assert!(json_args("").is_empty());
    }
}
