//! `zorn rollback <target> [--gen N] [--mode code|snapshot] [--yes]`.

use serde_json::{Value, json};

use super::{Command, connect, summary};
use crate::args::{Args, Spec};
use crate::output::{Ctx, Failure, Outcome, Success};

pub const COMMAND: Command = Command {
    name: "rollback",
    summary: "reactivate earlier code (code mode) or code and state (snapshot mode)",
    spec: Spec {
        usage: "zorn rollback <target> [--gen N] [--mode code|snapshot] [--probation-ticks N] [--deadline-ms N] [--yes]",
        valued: &["--gen", "--mode", "--probation-ticks", "--deadline-ms"],
        flags: &["--yes"],
        positional: (1, 1),
    },
    run,
};

/// What a snapshot rollback would discard, from `inspect`: the target generation (named, or the
/// most recently superseded one with different code) and its retained snapshot.
fn preview(inspect: &Value, generation: Option<u64>) -> Value {
    let active = inspect["generation"].as_u64();
    let active_hash = inspect["ir_hash"].as_str();
    let ring = inspect["history"]["ring"].as_array().cloned().unwrap_or_default();
    let target = generation.or_else(|| ring.iter().rev()
        .filter(|e| e["gen"].as_u64() != active && e["ir_hash"].as_str() != active_hash)
        .find_map(|e| e["gen"].as_u64()));
    let snapshot = target.and_then(|g| inspect["memory"]["snapshots"].as_array()
        .and_then(|s| s.iter().find(|s| s["gen"].as_u64() == Some(g)).cloned()));
    let tick = inspect["tick"].as_u64();
    let discarded = match (&snapshot, tick) {
        (Some(s), Some(t)) => s["tick"].as_u64().map(|st| t.saturating_sub(st)),
        _ => None,
    };
    json!({"active_gen": active, "target_gen": target, "current_tick": tick, "snapshot": snapshot, "discarded_ticks": discarded})
}

fn run(ctx: &mut Ctx, args: &Args) -> Outcome {
    let mode = args.get("--mode").unwrap_or("code");
    if !matches!(mode, "code" | "snapshot") { return Err(Failure::usage("--mode needs code or snapshot", args.usage)); }
    let generation = args.u64("--gen")?;
    let (_, mut client) = connect(ctx, args)?;
    let mut params = json!({"mode": mode});
    if let Some(g) = generation { params["generation"] = json!(g); }
    if let Some(n) = args.u64("--probation-ticks")? { params["probation_ticks"] = json!(n); }
    if let Some(n) = args.u64("--deadline-ms")? { params["deadline_ms"] = json!(n); }
    let mut preview_text = String::new();
    let mut preview_value = Value::Null;
    if mode == "snapshot" {
        let inspect = client.call("inspect", json!({"brief": true}))?;
        preview_value = preview(&inspect, generation);
        preview_text = format!("snapshot rollback to generation {} discards all state changes since tick {} ({} ticks)",
            preview_value["target_gen"], preview_value["snapshot"]["tick"], preview_value["discarded_ticks"]);
        if !ctx.json && !args.has("--yes") {
            return Err(Failure::usage(format!("{preview_text}; pass --yes to confirm"), args.usage)
                .with_detail("would_discard", preview_value));
        }
    }
    let mut result = client.call("rollback", params)?;
    if mode == "snapshot" { result["preview"] = preview_value; }
    let mut human = summary(&result, &["old_gen", "new_gen", "mode", "discarded_ticks"]);
    if !preview_text.is_empty() { human = format!("{preview_text}\n{human}"); }
    Ok(Success::with_human(result, human))
}
