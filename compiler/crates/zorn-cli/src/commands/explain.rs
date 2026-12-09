//! `zorn explain <CODE> | --list`: what a diagnostic, runtime error or trap means and how to fix it.

use zorn_syntax::diag::DiagCodeInfo;
use serde_json::{Value, json};

use super::Command;
use crate::args::{Args, Spec};
use crate::output::{Ctx, Failure, Outcome, Success};
use crate::runtime_codes::RUNTIME_CODES;

pub const COMMAND: Command = Command {
    name: "explain",
    summary: "what a diagnostic code, runtime error code or trap means and how to fix it",
    spec: Spec { usage: "zorn explain <CODE> | zorn explain --list", valued: &[], flags: &["--list"], positional: (0, 1) },
    run,
};

/// Every compiler crate's diagnostic table, by crate.
pub const DIAG_TABLES: &[(&str, &[DiagCodeInfo])] = &[
    ("zorn-syntax", zorn_syntax::DIAG_CODES),
    ("zorn-ir", zorn_ir::DIAG_CODES),
    ("zorn-check", zorn_check::DIAG_CODES),
    ("zorn-codegen-c", zorn_codegen_c::DIAG_CODES),
    ("zorn-cli", crate::DIAG_CODES),
];

/// Every entry, in table order: (code, source, kind, JSON entry).
pub fn entries() -> Vec<(&'static str, Value)> {
    let mut out = Vec::new();
    for (source, table) in DIAG_TABLES {
        for info in *table {
            let kind = if info.code.starts_with("W_") { "warning" } else { "diagnostic" };
            out.push((info.code, json!({"code": info.code, "source": source, "kind": kind, "title": info.title,
                "explanation": info.explanation, "example": info.example, "fix": info.fix_hint,
                "doc": zorn_cli::doc::link(info.code)})));
        }
    }
    for rc in RUNTIME_CODES {
        out.push((rc.code, json!({"code": rc.code, "source": "runtime", "kind": rc.kind, "title": rc.title,
            "explanation": rc.explanation, "example": rc.example, "fix": rc.remedy, "doc": zorn_cli::doc::link(rc.code)})));
    }
    out
}

/// Look up a code, accepting a trap name without its `TRAP_` prefix.
pub fn lookup(code: &str) -> Vec<Value> {
    let code = code.trim().trim_start_matches('#').to_ascii_uppercase();
    let all = entries();
    let found: Vec<Value> = all.iter().filter(|(c, _)| *c == code).map(|(_, v)| v.clone()).collect();
    if !found.is_empty() || code.starts_with("TRAP_") { return found; }
    let trap = format!("TRAP_{code}");
    all.into_iter().filter(|(c, _)| *c == trap).map(|(_, v)| v).collect()
}

fn render(entry: &Value) -> String {
    let s = |k: &str| entry[k].as_str().unwrap_or("").to_string();
    let doc = entry["doc"]["command"].as_str().map(|c| format!("doc:     {c}\n")).unwrap_or_default();
    format!("{} — {} [{}]\n\n{}\n\nexample: {}\nfix:     {}\n{doc}", s("code"), s("title"), s("source"), s("explanation"), s("example"), s("fix"))
}

fn run(_ctx: &mut Ctx, args: &Args) -> Outcome {
    if args.has("--list") {
        if !args.pos.is_empty() { return Err(Failure::usage("--list takes no code", args.usage)); }
        let list: Vec<Value> = entries().into_iter().map(|(_, v)| json!({"code": v["code"], "source": v["source"],
            "kind": v["kind"], "title": v["title"]})).collect();
        let human = list.iter().map(|v| format!("{:<32} {:<13} {}", v["code"].as_str().unwrap_or(""),
            v["source"].as_str().unwrap_or(""), v["title"].as_str().unwrap_or(""))).collect::<Vec<_>>().join("\n");
        return Ok(Success::with_human(json!({"codes": list}), human));
    }
    let Some(code) = args.pos.first() else { return Err(Failure::usage("missing code", args.usage)) };
    let found = lookup(code);
    if found.is_empty() {
        let upper = code.to_ascii_uppercase();
        let stem = upper.trim_start_matches("E_").trim_start_matches("W_").trim_start_matches("TRAP_");
        let mut similar: Vec<&str> = entries().into_iter().map(|(c, _)| c)
            .filter(|c| !stem.is_empty() && c.contains(stem)).collect();
        similar.dedup();
        return Err(Failure::usage(format!("unknown code {code:?}; `zorn explain --list` lists every code"), args.usage)
            .with_detail("similar", json!(similar)));
    }
    let human = found.iter().map(render).collect::<Vec<_>>().join("\n");
    let code = found[0]["code"].clone();
    Ok(Success::with_human(json!({"code": code, "entries": found}), human))
}

#[cfg(test)]
mod tests {
    #[test]
    fn every_registered_code_has_one_complete_explanation() {
        let mut seen = std::collections::BTreeSet::new();
        for (code, entry) in super::entries() {
            assert!(seen.insert(code), "duplicate explanation for {code}");
            for field in ["title", "explanation", "example", "fix"] {
                assert!(entry[field].as_str().is_some_and(|s| !s.trim().is_empty()), "{code}: missing {field}");
            }
        }
    }
}
