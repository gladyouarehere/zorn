//! Translate typed JSON arguments into literals, never interpolate unvalidated user text.
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

use zorn_ir::{ProgramIr, TypeTable, qname, type_name};
use zorn_syntax::{CellMemberKind, FileKind, ItemKind, Mode, Signature};
use serde::de::{Deserializer as _, MapAccess, Visitor};
use serde_json::{json, value::RawValue};

use super::{Command, connect, unit, verify};
use crate::args::{Args, Spec};
use crate::output::{Ctx, EXIT_DIAGNOSTICS, Failure, Outcome};

pub const COMMAND: Command = Command {
    name: "call", summary: "invoke a live entry with typed JSON arguments",
    spec: Spec { usage: "zorn call <target> <fn> [json-args...] [--deadline-ms N]",
        valued: &["--deadline-ms"], flags: &[], positional: (2, usize::MAX) },
    run,
};

fn entry<'a>(ir: &'a ProgramIr, name: &str) -> Option<&'a Signature> {
    let FileKind::Program(items) = &ir.ast.kind else { return None };
    let (cell, state) = items.iter().find_map(|item| match &item.kind {
        ItemKind::Cell { name, members } => members.iter().find_map(|m| match &m.kind {
            CellMemberKind::State(s) => Some((name.as_str(), s)), _ => None,
        }), _ => None,
    })?;
    let member = name.strip_prefix(cell).and_then(|s| s.strip_prefix('.')).unwrap_or(name);
    if matches!(member, "init" | "step" | "destroy") { return None; }
    items.iter().find_map(|item| {
        let ItemKind::Function(f) = &item.kind else { return None };
        let sig = &f.signature;
        let first = sig.params.first()?;
        (sig.name.name == cell && sig.name.member.as_deref() == Some(member)
            && matches!(first.mode, Mode::In | Mode::InOut) && type_name(&first.ty) == *state).then_some(sig)
    })
}

// These types have an inspection encoding but cannot be constructed from a call argument.
fn contains_handles<'a>(types: &'a TypeTable, root: &'a str) -> bool {
    let mut seen = BTreeSet::new();
    let mut pending = vec![root];
    while let Some(name) = pending.pop() {
        if !seen.insert(name) { continue; }
        if let Some(t) = types.get(name) {
            if matches!(t.kind.as_str(), "handle" | "arena" | "bytes" | "seq" | "string") { return true; }
            pending.extend(t.elem.as_deref());
            pending.extend(t.fields.iter().map(|f| f.ty.as_str()));
        }
    }
    false
}

fn float(v: &RawValue, ty: &str) -> Option<String> {
    let n = v.get();
    if n.starts_with('"') {
        let s: String = serde_json::from_str(n).ok()?;
        let numerator = match s.as_str() { "NaN" => "0.0", "Infinity" => "1.0", "-Infinity" => "-1.0", _ => return None };
        return Some(format!("({numerator}{ty} / 0.0{ty})"));
    }
    if ty == "f32" {
        let x: f32 = n.parse().ok()?;
        x.is_finite().then(|| format!("{x:?}f32"))
    } else {
        let x: f64 = n.parse().ok()?;
        x.is_finite().then(|| format!("{x:?}f64"))
    }
}

fn fields(v: &RawValue) -> Option<BTreeMap<String, &RawValue>> {
    struct Fields;
    impl<'de> Visitor<'de> for Fields {
        type Value = BTreeMap<String, &'de RawValue>;

        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("an object with one value per field")
        }

        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
            let mut fields = BTreeMap::new();
            while let Some((name, value)) = map.next_entry()? {
                if fields.insert(name, value).is_some() {
                    return Err(serde::de::Error::custom("duplicate argument field"));
                }
            }
            Ok(fields)
        }
    }
    serde_json::Deserializer::from_str(v.get()).deserialize_map(Fields).ok()
}

// Keep JSON number tokens intact until the declared leaf type determines their precision.
fn literal(types: &TypeTable, ty: &str, v: &RawValue, out: &mut String) -> Option<()> {
    let t = types.get(ty)?;
    match t.kind.as_str() {
        "struct" => {
            let fields = fields(v)?;
            if fields.len() != t.fields.len() { return None; }
            write!(out, "{ty} {{").ok()?;
            for f in &t.fields {
                write!(out, "{}: ", f.name).ok()?;
                literal(types, &f.ty, fields.get(&f.name)?, out)?;
                out.push(',');
            }
            out.push('}');
        }
        "enum" => {
            let variant: String = serde_json::from_str(v.get()).ok()?;
            if !t.variants.contains(&variant) { return None; }
            write!(out, "{ty}::{variant}").ok()?;
        }
        // A unit variant is its name; a payload variant `{"V": v}` names exactly one payload variant (§10.6.3).
        "payload_enum" => match serde_json::from_str::<String>(v.get()) {
            Ok(variant) => {
                if !t.variants.contains(&variant) || t.fields.iter().any(|f| f.name == variant) { return None; }
                write!(out, "{ty}::{variant}").ok()?;
            }
            Err(_) => {
                let fields = fields(v)?;
                let [(variant, payload)] = <[_; 1]>::try_from(fields.into_iter().collect::<Vec<_>>()).ok()?;
                let field = t.fields.iter().find(|f| f.name == variant)?;
                write!(out, "{ty}::{variant}(").ok()?;
                literal(types, &field.ty, payload, out)?;
                out.push(')');
            }
        },
        "array" => {
            let a: Vec<&RawValue> = serde_json::from_str(v.get()).ok()?;
            if a.len() != t.count? as usize { return None; }
            out.push('[');
            for x in a { literal(types, t.elem.as_deref()?, x, out)?; out.push(','); }
            out.push(']');
        }
        "option" => {
            if v.get() == "null" { out.push_str("None"); } else {
                let fields = fields(v)?;
                if fields.len() != 1 { return None; }
                out.push_str("Some(");
                literal(types, t.elem.as_deref()?, fields.get("some")?, out)?;
                out.push(')');
            }
        }
        _ if ty == "bool" => out.push_str(match v.get() { "true" => "true", "false" => "false", _ => return None }),
        _ if matches!(ty, "f32" | "f64") => out.push_str(&float(v, ty)?),
        _ if ty.starts_with(['u', 'i']) => {
            let bits = t.size * 8;
            let n: i128 = v.get().parse().ok()?;
            let signed = ty.starts_with('i');
            let limit = 1i128 << (bits - u32::from(signed));
            if n < if signed { -limit } else { 0 } || n >= limit { return None; }
            write!(out, "{n}{ty}").ok()?;
        }
        _ => return None,
    }
    Some(())
}

fn run(ctx: &mut Ctx, args: &Args) -> Outcome {
    let deadline = unit::deadline(args)?;
    let (_, mut client) = connect(ctx, args)?;
    let live = verify::fetch_live(&mut client)?;
    let name = &args.pos[1];
    let bad = |msg: String| Failure::new(EXIT_DIAGNOSTICS, "E_CALL_ARG", msg, json!({"entry": name}));
    let sig = entry(&live.ir, name).ok_or_else(|| bad(format!("{name} is not an entry of the live cell")))?;
    let params = &sig.params[1..];
    if params.len() != args.pos.len() - 2 {
        let mut f = bad(format!("{name} expects {} JSON argument(s), got {}", params.len(), args.pos.len() - 2));
        if let Some(p) = params.get(args.pos.len() - 2) { f = f.with_detail("parameter", json!(p.name)).with_detail("expected", json!(type_name(&p.ty))); }
        return Err(f);
    }
    let read_only = sig.params[0].mode == Mode::In;
    let ret = sig.ret.as_ref().map(type_name);
    let eval = read_only && sig.caps.as_deref().unwrap_or_default().is_empty()
        && ret.as_ref().is_some_and(|ty| live.ir.types.get(ty).is_some_and(|t| t.copy));
    let mut prefix = String::new();
    let mut call = format!("{}({} state", qname(&sig.name), if read_only { "in" } else { "inout" });
    for (i, (p, arg)) in params.iter().zip(&args.pos[2..]).enumerate() {
        let ty = type_name(&p.ty);
        if contains_handles(&live.ir.types, &ty) {
            return Err(Failure::new(EXIT_DIAGNOSTICS, "E_CALL_ARG_UNSUPPORTED", format!("{}: {ty} has no JSON argument encoding", p.name),
                json!({"parameter":p.name,"expected":ty,"hint":"Read the value from state inside exec."})));
        }
        let invalid = || bad(format!("{}: expected {ty} in JSON encoding", p.name))
            .with_detail("parameter", json!(p.name)).with_detail("expected", json!(ty));
        let v = serde_json::from_str(arg).map_err(|_| invalid())?;
        call.push_str(", ");
        if p.mode == Mode::InOut {
            write!(prefix, "let mut arg{i}: {ty} = ").unwrap();
            literal(&live.ir.types, &ty, v, &mut prefix).ok_or_else(invalid)?;
            prefix.push_str(";\n");
            write!(call, "inout arg{i}").unwrap();
        } else {
            if p.mode == Mode::In { call.push_str("in "); }
            literal(&live.ir.types, &ty, v, &mut call).ok_or_else(invalid)?;
        }
    }
    call.push(')');
    let checked = if eval && prefix.is_empty() {
        ctx.add_source("<eval>", &call);
        zorn_check::check_eval(&live.ir, &call)
    } else {
        if ret.is_some() { prefix.push_str("return "); }
        prefix.push_str(&call);
        prefix.push(';');
        ctx.add_source(if eval { "<eval>" } else { "<exec>" }, &prefix);
        if eval { zorn_check::check_call_eval(&live.ir, &prefix, ret.as_deref().unwrap()) }
        else { zorn_check::check_exec(&live.ir, &prefix, ret.as_deref()) }
    };
    unit::submit(ctx, &mut client, &live, checked, deadline)
}

#[cfg(test)]
#[path = "../../tests/cli_modules/call_args.rs"]
mod call_args;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn payload_variants_arrive_as_one_member_objects() {
        let (ast, mut diagnostics) = zorn_syntax::parse_program("struct P { x: u8 } enum R { Ok(P), Err(i64), Empty }", "call.zorn");
        let types = zorn_ir::layouts(&ast.unwrap(), &mut diagnostics);
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
        let render = |json: &str| {
            let mut out = String::new();
            literal(&types, "R", &serde_json::from_str::<Box<RawValue>>(json).unwrap(), &mut out).map(|()| out)
        };
        assert_eq!(render(r#""Empty""#).as_deref(), Some("R::Empty"));
        assert_eq!(render(r#"{"Err": -3}"#).as_deref(), Some("R::Err(-3i64)"));
        assert_eq!(render(r#"{"Ok": {"x": 7}}"#).as_deref(), Some("R::Ok(P {x: 7u8,})"));
        for invalid in [r#""Ok""#, r#""Missing""#, r#"{"Empty": 1}"#, r#"{"Err": 1, "Ok": {"x": 1}}"#, "{}", r#"{"Err": "x"}"#, "3", "null"] {
            assert_eq!(render(invalid), None, "{invalid}");
        }
    }
}
