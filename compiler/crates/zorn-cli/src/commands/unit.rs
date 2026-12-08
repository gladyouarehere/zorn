//! Compile against the exact live IR; keep the private binary until the RPC finishes.
use std::io::Read;

use zorn_check::{CheckedUnit, Platform, UnitKind, check_eval, check_exec};
use zorn_codegen_c::{BuildOptions, build_unit};
use zorn_syntax::Diagnostic;
use serde_json::json;

use super::{Command, connect};
use crate::args::{Args, Spec};
use crate::client::Client;
use crate::output::{Ctx, Failure, Outcome, Success};
use crate::pipeline::{self, Live, Scratch};

pub const EVAL: Command = Command {
    name: "eval", summary: "evaluate a pure expression against live state",
    spec: Spec { usage: "zorn eval <target> <expr | - | -f file> [--deadline-ms N]",
        valued: &["-f", "--deadline-ms"], flags: &[], positional: (1, 2) },
    run: |ctx, args| run(ctx, args, UnitKind::Eval),
};
pub const EXEC: Command = Command {
    name: "exec", summary: "execute a verified state transaction",
    spec: Spec { usage: "zorn exec <target> <stmts | - | -f file> [--returns T] [--deadline-ms N]",
        valued: &["-f", "--deadline-ms", "--returns"], flags: &[], positional: (1, 2) },
    run: |ctx, args| run(ctx, args, UnitKind::Exec),
};

fn run(ctx: &mut Ctx, args: &Args, kind: UnitKind) -> Outcome {
    let deadline = deadline(args)?;
    let label = if matches!(kind, UnitKind::Eval) { "<eval>" } else { "<exec>" };
    let bytes;
    let source = match (args.get("-f"), args.pos.get(1).map(String::as_str)) {
        (None, Some("-")) | (Some("-"), None) => {
            let mut input = Vec::new();
            std::io::stdin().read_to_end(&mut input).map_err(|e| Failure::io("<stdin>", "read", &e))?;
            bytes = input;
            &bytes[..]
        }
        (Some(path), None) => { bytes = std::fs::read(path).map_err(|e| Failure::io(path, "read", &e))?; &bytes[..] }
        (None, Some(s)) => s.as_bytes(),
        _ => return Err(Failure::usage("supply exactly one source: text, - for stdin, or -f file", args.usage)),
    };
    let source = std::str::from_utf8(source).map_err(|_| {
        ctx.extend(zorn_syntax::lex(source, label).1);
        Failure::diagnostics(&ctx.diagnostics)
    })?;
    let (_, mut client) = connect(ctx, args)?;
    let live = zorn_cli::parameterized_call::fetch_live(&mut client)?;
    let checked = match kind {
        UnitKind::Eval => check_eval(&live.ir, source),
        UnitKind::Exec => check_exec(&live.ir, source, args.get("--returns")),
    };
    ctx.add_source(label, source);
    submit(ctx, &mut client, &live, checked, deadline)
}

pub(super) fn deadline(args: &Args) -> Result<Option<u32>, Failure> {
    args.u64("--deadline-ms")?.map(|n| u32::try_from(n)
        .map_err(|_| Failure::usage("--deadline-ms exceeds u32", args.usage))).transpose()
}

pub(super) fn submit(ctx: &mut Ctx, client: &mut Client, live: &Live,
    checked: Result<CheckedUnit, Vec<Diagnostic>>, deadline: Option<u32>) -> Outcome {
    let unit = checked.map_err(|ds| { ctx.extend(ds); Failure::diagnostics(&ctx.diagnostics) })?;
    ctx.extend(unit.diagnostics().iter().cloned());
    let method = match unit.kind() { UnitKind::Eval => "eval", UnitKind::Exec => "exec" };
    let scratch = Scratch::new(method)?;
    let artifact = build_unit(&live.ir, &unit, Platform::base(), &scratch.0, &BuildOptions::default())
        .map_err(pipeline::codegen_failure)?;
    let mut params = json!({"so_path": artifact.so_path, "base_ir_hash": live.ir_hash});
    if let Some(ms) = deadline { params["deadline_ms"] = json!(ms); }
    // The value keeps the host's bytes: struct fields in declaration order (DESIGN.md §8.7).
    let (reply, raw) = client.call_keeping(method, params, "value")?;
    let human = match (&raw, reply.get("value")) {
        (Some(raw), _) => raw.get().to_string(),
        (None, Some(v)) => v.to_string(),
        (None, None) => "applied".into(),
    };
    Ok(Success::with_human(reply, human).keeping("value", raw))
}

pub(super) fn submit_parameterized(ctx: &mut Ctx, client: &mut Client, live: &Live,
    name: &str, values: &[zorn_cli::parameterized_call::Argument], deadline: Option<u32>) -> Outcome {
    let prepared = zorn_cli::parameterized_call::PreparedCall::prepare_live(ctx, client, live, name)?;
    let result = prepared.run(client, values, deadline);
    let release = prepared.release(client);
    let (reply, raw) = result?;
    release?;
    let human = match (&raw, reply.get("value")) {
        (Some(raw), _) => raw.get().to_string(),
        (None, Some(v)) => v.to_string(),
        (None, None) => "applied".into(),
    };
    Ok(Success::with_human(reply, human).keeping("value", raw))
}
