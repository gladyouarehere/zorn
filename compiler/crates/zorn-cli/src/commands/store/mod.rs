//! Inspect published state anchors without opening a host or replaying cell code.
mod checkpoint;
mod journal;

use std::path::Path;

use serde_json::{Value, json};
use super::Command;
use crate::args::{Args, Spec};
use crate::output::{Ctx, EXIT_OK, EXIT_TARGET, Failure, Outcome, Success};
use journal::{Anchor, Journal};

pub const COMMAND: Command = Command {
    name: "store",
    summary: "list offline commits, inspect a checkpoint, or diff two generations",
    spec: Spec { usage: "zorn store list DIR | state DIR CHECKPOINT_SEQ | diff DIR FROM_GEN TO_GEN", valued: &[], flags: &[], positional: (2, 4) },
    run,
};

fn retained(dir: &Path, a: &Anchor) -> Result<bool, Failure> {
    let path = dir.join(format!("checkpoints/{}.zornstate", a.seq));
    path.try_exists().map_err(|e| Failure::io(path, "inspect checkpoint", &e))
}

fn identity(a: &Anchor) -> Value {
    json!({"seq": a.seq, "commit": a.commit, "gen": a.generation, "tick": a.tick, "bytes": a.bytes})
}

fn generation<'a>(dir: &Path, journal: &'a Journal, number: u64) -> Result<&'a Anchor, Failure> {
    for a in journal.anchors.iter().rev().filter(|a| a.generation == number) {
        if retained(dir, a)? { return Ok(a); }
    }
    Err(Failure::new(EXIT_TARGET, "E_TARGET_NOT_FOUND", "no retained checkpoint for generation", json!({"gen": number})))
}

fn snapshot(dir: &Path, journal: &Journal, a: &Anchor) -> Result<(Value, Value), Failure> {
    let m = journal.manifest(dir, a)?;
    let value = checkpoint::state(dir, a, &m)?;
    let mut info = identity(a);
    info["ir_hash"] = m.ir_hash.into();
    info["state_type_hash"] = m.state_type_hash.into();
    Ok((info, value))
}

// String path segments are object keys; numeric segments are zero-based array indices.
fn changes(path: &mut Vec<Value>, before: Option<&Value>, after: Option<&Value>, out: &mut Vec<Value>) {
    let mut child = |key, b, a| {
        path.push(key);
        changes(path, b, a, out);
        path.pop();
    };
    match (before, after) {
        (Some(Value::Object(b)), Some(Value::Object(a))) => {
            for (k, v) in b { child(json!(k), Some(v), a.get(k)); }
            for (k, v) in a { if !b.contains_key(k) { child(json!(k), None, Some(v)); } }
        }
        (Some(Value::Array(b)), Some(Value::Array(a))) => {
            for i in 0..b.len().max(a.len()) { child(json!(i), b.get(i), a.get(i)); }
        }
        _ if before != after => {
            let mut change = json!({"path": path});
            if let Some(b) = before { change["before"] = b.clone(); }
            if let Some(a) = after { change["after"] = a.clone(); }
            out.push(change);
        }
        _ => {}
    }
}

fn run(_: &mut Ctx, args: &Args) -> Outcome {
    let dir = Path::new(&args.pos[1]);
    let id = |i, name| args.pos_u64(i, name)?.ok_or_else(|| Failure::usage(format!("missing {name}"), args.usage));
    let result = match (args.pos[0].as_str(), args.pos.len()) {
        ("list", 2) => {
            let j = Journal::open(dir)?;
            let checkpoints = j.anchors.iter().map(|a| {
                let mut info = identity(a);
                info["retained"] = retained(dir, a)?.into();
                Ok(info)
            }).collect::<Result<Vec<_>, Failure>>()?;
            Value::from_iter([("commits", Value::Array(j.commits)), ("checkpoints", Value::Array(checkpoints))])
        }
        ("state", 3) => {
            let seq = id(2, "checkpoint sequence")?;
            let j = Journal::open(dir)?;
            let a = j.anchors.iter().find(|a| a.seq == seq);
            let missing = || Failure::new(EXIT_TARGET, "E_TARGET_NOT_FOUND", "no retained checkpoint at sequence", json!({"seq": seq}));
            let a = a.ok_or_else(missing)?;
            if !retained(dir, a)? { return Err(missing()); }
            let (anchor, value) = snapshot(dir, &j, a)?;
            Value::from_iter([("checkpoint", anchor), ("value", value)])
        }
        ("diff", 4) => {
            let (from, to) = (id(2, "from generation")?, id(3, "to generation")?);
            let j = Journal::open(dir)?;
            let (anchor, b) = snapshot(dir, &j, generation(dir, &j, from)?)?;
            let mut diff = Vec::new();
            let to_anchor = if from == to { anchor.clone() } else {
                let (to_anchor, a) = snapshot(dir, &j, generation(dir, &j, to)?)?;
                changes(&mut Vec::new(), Some(&b), Some(&a), &mut diff);
                to_anchor
            };
            Value::from_iter([("from", anchor), ("to", to_anchor), ("changes", Value::Array(diff))])
        }
        _ => return Err(Failure::usage("expected list, state, or diff with the indicated operands", args.usage)),
    };
    Ok(Success { result, human: None, kept: Vec::new(), verbatim: false, exit: EXIT_OK })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diff_distinguishes_absence_from_null_and_indices_from_fields() {
        let before = json!({"a": [1, null], "old": null});
        let after = json!({"a": [2], "new": null});
        let mut diff = vec![];
        changes(&mut vec![], Some(&before), Some(&after), &mut diff);
        assert_eq!(json!(diff), json!([
            {"path":["a",0], "before":1, "after":2}, {"path":["a",1], "before":null},
            {"path":["old"], "before":null}, {"path":["new"], "after":null}
        ]));
    }
}
