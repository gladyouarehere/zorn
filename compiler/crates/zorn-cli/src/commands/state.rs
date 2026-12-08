//! `zorn state <target> [--path P] [--limit N] [--offset N] [--depth N]`.

use serde_json::value::RawValue;
use serde_json::{Map, Value, json};

use super::{Command, connect};
use crate::args::{Args, Spec};
use crate::output::{Ctx, Outcome, Success, pretty_raw};

pub const COMMAND: Command = Command {
    name: "state",
    summary: "typed JSON of the live state or a sub-value",
    spec: Spec { usage: "zorn state <target> [--path P] [--limit N] [--offset N] [--depth N]",
        valued: &["--path", "--limit", "--offset", "--depth"], flags: &[], positional: (1, 1) },
    run,
};

/// The value is the host's text, so struct fields stay in declaration order (DESIGN.md §8.7).
fn human(v: &Value, raw: Option<&RawValue>) -> String {
    let value = raw.map_or_else(|| serde_json::to_string_pretty(&v["value"]).unwrap_or_default(), |r| pretty_raw(r.get()));
    let mut text = format!("{} #{}\n{}", v["type"].as_str().unwrap_or("?"), v["type_hash"].as_str().unwrap_or("?"), value);
    if v["truncated"] == json!(true) { text.push_str(&format!("\n(truncated; total {})", v["total"])); }
    text
}

fn run(ctx: &mut Ctx, args: &Args) -> Outcome {
    let mut params = Map::new();
    if let Some(path) = args.get("--path") { params.insert("path".into(), json!(path)); }
    for (flag, key) in [("--limit", "limit"), ("--offset", "offset"), ("--depth", "depth")] {
        if let Some(n) = args.u64(flag)? { params.insert(key.into(), json!(n)); }
    }
    let (_, mut client) = connect(ctx, args)?;
    let (result, raw) = client.call_keeping("state", Value::Object(params), "value")?;
    let text = human(&result, raw.as_deref());
    Ok(Success::with_human(result, text).keeping("value", raw))
}
