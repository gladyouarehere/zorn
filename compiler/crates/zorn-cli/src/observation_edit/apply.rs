//! Applying a located owner (DESIGN.md §8.8.2): a verified `exec` unit whose first statements
//! recheck the object lifetime and the owner's value in the cell thread, or a scope-checked
//! producer patch. Both carry the pinned `base_ir_hash` and `base_generation`, so the host refuses
//! them against any other base before anything runs.

use std::collections::BTreeMap;

use zorn_check::check_exec;
use zorn_codegen_c::{BuildOptions, build_unit};
use zorn_ir::{ProgramIr, TypeLayout};
use serde_json::{Value, json};

use super::{Candidate, Current, EditError, Material, Scope, StateBindings, join};
use crate::client::Client;
use crate::navigation_index::{Base, Def, DefKind, build_index};
use crate::output::Ctx;
use crate::pipeline::{self, Live, Scratch};
use crate::window_scene::Owner;

/// Return codes of the generated unit.
const APPLIED: u64 = 0;
const OBJECT_GONE: u64 = 1;
const OWNER_CHANGED: u64 = 2;

/// The running program, which must be exactly the pinned base's.
fn fetch_live(client: &mut Client, base: &Base) -> Result<Live, EditError> {
    let inspect = client.call("inspect", json!({"brief": true}))?;
    let source = client.call("source", json!({"format": "ir"}))?;
    let ir_hash = source["ir_hash"].as_str().unwrap_or_default().to_string();
    if ir_hash != base.ir_hash || inspect["ir_hash"].as_str() != Some(ir_hash.as_str()) || inspect["generation"].as_u64() != Some(base.generation) {
        // The caller restates this with the observed base.
        return Err(EditError::new("E_UNIT_STALE_BASE", "the running program changed", json!({})));
    }
    let text = source["text"].as_str().unwrap_or_default();
    let ir = zorn_ir::parse(text.as_bytes())
        .map_err(|e| EditError::new("E_INTERNAL", format!("cannot decode the live program's ir.json: {e}"), json!({})))?;
    let local = pipeline::finalize(&ir)?;
    if local.ir_hash != ir_hash {
        return Err(EditError::new("E_INTERNAL", "the live ir.json does not reproduce the live ir_hash", json!({})));
    }
    let granted: Vec<String> = inspect["caps"]["granted"].as_array()
        .map(|a| a.iter().filter_map(|c| c.as_str().map(String::from)).collect())
        .unwrap_or_default();
    // No reuse of cached verification: a guarded edit is always verified from scratch.
    let native_platform = pipeline::standalone_platform(&granted, &ir.ast)?;
    Ok(Live { cell_name: local.manifest.cell_name, ir, ir_hash, granted, native_platform, generation: inspect["generation"].clone(), base: None })
}

enum Segment<'a> {
    Field(&'a str),
    Index(u64),
}

/// Split a checked place path into its segments.
fn segments(path: &str) -> Vec<Segment<'_>> {
    let mut out = Vec::new();
    for part in path.split('.') {
        let (name, mut rest) = part.split_at(part.find('[').unwrap_or(part.len()));
        if !name.is_empty() {
            out.push(Segment::Field(name));
        }
        while let Some(after) = rest.strip_prefix('[') {
            let (digits, tail) = after.split_once(']').expect("checked path");
            out.push(Segment::Index(digits.parse().expect("checked path")));
            rest = tail;
        }
    }
    out
}

/// The layout of the value at `path` below the state, or why the path cannot be edited: a
/// missing field, a non-array index or an index beyond the fixed extent (`object`).
fn layout_at<'a>(ir: &'a ProgramIr, state: &str, path: &str) -> Result<&'a TypeLayout, &'static str> {
    let mut ty = ir.types.get(state).ok_or("binding_path")?;
    for segment in segments(path) {
        let next = match segment {
            Segment::Field(name) if ty.kind == "struct" => ty.fields.iter().find(|f| f.name == name).map(|f| &f.ty),
            Segment::Index(i) if ty.kind == "array" => {
                if i >= u64::from(ty.count.unwrap_or(0)) {
                    return Err("object");
                }
                ty.elem.as_ref()
            }
            _ => None,
        };
        ty = ir.types.get(next.ok_or("binding_path")?).ok_or("binding_path")?;
    }
    Ok(ty)
}

/// A typed literal for a JSON scalar of `ty`, or `None` when it is not representable.
fn literal(ty: &str, value: &Value) -> Option<String> {
    if ty == "bool" {
        return value.as_bool().map(|b| b.to_string());
    }
    if ty == "f32" {
        return Some(format!("{:?}f32", finite_f32(value)?));
    }
    let (min, max): (i128, i128) = match ty {
        "i8" => (i8::MIN.into(), i8::MAX.into()),
        "u8" => (0, u8::MAX.into()),
        "i16" => (i16::MIN.into(), i16::MAX.into()),
        "u16" => (0, u16::MAX.into()),
        "i32" => (i32::MIN.into(), i32::MAX.into()),
        "u32" => (0, u32::MAX.into()),
        "i64" => (i64::MIN.into(), i64::MAX.into()),
        "u64" | "usize" => (0, u64::MAX.into()),
        _ => return None,
    };
    let n: i128 = match value {
        Value::Number(n) => n.as_i64().map(i128::from).or_else(|| n.as_u64().map(i128::from))?,
        _ => return None,
    };
    if n < min || n > max {
        return None;
    }
    Some(if n >= 0 {
        format!("{n}{ty}")
    } else if n == min {
        // The magnitude of the minimum does not fit the type.
        format!("(-{}{ty} - 1{ty})", -(n + 1))
    } else {
        format!("(-{}{ty})", -n)
    })
}

fn finite_f32(value: &Value) -> Option<f32> {
    let number = value.as_f64()?;
    if !number.is_finite() {
        return None;
    }
    let rounded = number as f32;
    (rounded.is_finite() && (number == 0.0 || rounded != 0.0)).then_some(rounded)
}

fn editable_type(ir: &ProgramIr, layout: &TypeLayout) -> bool {
    match layout.kind.as_str() {
        "primitive" => matches!(layout.name.as_str(), "bool" | "i8" | "u8" | "i16" | "u16" | "i32" | "u32" | "i64" | "u64" | "usize" | "f32"),
        "struct" => layout.fields.iter().all(|field| ir.types.get(&field.ty).is_some_and(|ty| editable_type(ir, ty))),
        "array" | "option" => layout.elem.as_ref().and_then(|elem| ir.types.get(elem)).is_some_and(|ty| editable_type(ir, ty)),
        _ => false,
    }
}

pub(super) fn editable_paths(client: &mut Client, base: &Base, paths: &[&str]) -> Result<bool, EditError> {
    let live = fetch_live(client, base)?;
    let state = pipeline::finalize(&live.ir)?.manifest.state_type;
    Ok(paths.iter().all(|path| layout_at(&live.ir, &state, path).is_ok_and(|ty| editable_type(&live.ir, ty))))
}

/// Construct a value from the reflected type, and report the f32 values actually written.
fn replacement(ir: &ProgramIr, layout: &TypeLayout, value: &Value) -> Option<(String, Value)> {
    match layout.kind.as_str() {
        "primitive" => {
            let text = literal(&layout.name, value)?;
            let result = if layout.name == "f32" {
                if value.as_f64()?.abs() > f64::from(f32::MAX) { return None; }
                Value::Number(serde_json::Number::from_f64(f64::from(finite_f32(value)?))?)
            } else {
                value.clone()
            };
            Some((text, result))
        }
        "struct" => {
            let members = value.as_object()?;
            if members.len() != layout.fields.len() { return None; }
            let mut fields = Vec::new();
            let mut result = serde_json::Map::new();
            for field in &layout.fields {
                let (text, value) = replacement(ir, ir.types.get(&field.ty)?, members.get(&field.name)?)?;
                fields.push(format!("{}: {text}", field.name));
                result.insert(field.name.clone(), value);
            }
            Some((format!("{} {{ {} }}", layout.name, fields.join(", ")), Value::Object(result)))
        }
        "array" => {
            let items = value.as_array()?;
            if items.len() != layout.count? as usize { return None; }
            let elem = ir.types.get(layout.elem.as_ref()?)?;
            let mut texts = Vec::new();
            let mut values = Vec::new();
            for item in items {
                let (text, value) = replacement(ir, elem, item)?;
                texts.push(text);
                values.push(value);
            }
            Some((format!("[{}]", texts.join(", ")), Value::Array(values)))
        }
        "option" if value.is_null() => Some(("None".into(), Value::Null)),
        "option" => {
            let members = value.as_object()?;
            if members.len() != 1 { return None; }
            let (text, value) = replacement(ir, ir.types.get(layout.elem.as_ref()?)?, members.get("some")?)?;
            Some((format!("Some({text})"), json!({"some": value})))
        }
        _ => None,
    }
}

/// Compare each reflected leaf inside the same unit that performs the write.
fn equal_checks(ir: &ProgramIr, layout: &TypeLayout, place: &str, value: &Value, code: u64, out: &mut Vec<String>) -> Option<()> {
    match layout.kind.as_str() {
        "primitive" => {
            let lit = literal(&layout.name, value)?;
            out.push(format!("if {place} != {lit} {{ return {code}u8; }}"));
            if layout.name == "f32" {
                let number = finite_f32(value)?;
                if number == 0.0 {
                    let wrong_sign = if number.is_sign_negative() { ">" } else { "<" };
                    out.push(format!("if (1.0f32 / {place}) {wrong_sign} 0.0f32 {{ return {code}u8; }}"));
                }
            }
        }
        "enum" => {
            let variant = value.as_str()?;
            if !layout.variants.iter().any(|v| v == variant) { return None; }
            out.push(format!("if {place} != {}::{variant} {{ return {code}u8; }}", layout.name));
        }
        "struct" => {
            let members = value.as_object()?;
            if members.len() != layout.fields.len() { return None; }
            for field in &layout.fields {
                let child = ir.types.get(&field.ty)?;
                equal_checks(ir, child, &format!("{place}.{}", field.name), members.get(&field.name)?, code, out)?;
            }
        }
        "array" => {
            let items = value.as_array()?;
            let elem = ir.types.get(layout.elem.as_ref()?)?;
            if items.len() != layout.count? as usize { return None; }
            for (i, item) in items.iter().enumerate() {
                equal_checks(ir, elem, &format!("{place}[{i}]"), item, code, out)?;
            }
        }
        "option" if value.is_null() => {
            out.push(format!("if is_some({place}) {{ return {code}u8; }}"));
        }
        "option" => {
            let members = value.as_object()?;
            if members.len() != 1 { return None; }
            let elem = ir.types.get(layout.elem.as_ref()?)?;
            let binding = format!("__observation_guard_{}", out.len());
            out.push(format!("if is_none({place}) {{ return {code}u8; }}"));
            out.push(format!("let {binding} = unwrap({place});"));
            equal_checks(ir, elem, &binding, members.get("some")?, code, out)?;
        }
        _ => return None,
    }
    Some(())
}

/// Build, verify and submit the guarded state transaction.
#[allow(clippy::too_many_arguments)]
pub(super) fn state_edit(
    client: &mut Client,
    bindings: &StateBindings,
    base: &Base,
    target: &Candidate,
    scope: Scope,
    current: &Current,
    material: Option<&Material>,
    value: &Value,
    gate: &mut super::FrameGate,
    frames: &mut dyn crate::window_scene::FrameSource,
    req: &super::Request,
    guard: &super::Guard,
) -> Result<Value, EditError> {
    let live = fetch_live(client, base)?;
    let state = pipeline::finalize(&live.ir)?.manifest.state_type;
    let place = &current.path;
    let leaf = layout_at(&live.ir, &state, place).map_err(|reason| match reason {
        "object" => EditError::stale_selection("object"),
        reason => EditError::unsupported(reason, json!({})),
    })?;
    let (new, written) = replacement(&live.ir, leaf, value)
        .ok_or_else(|| EditError::unsupported("value", json!({"type": leaf.name, "value": value})))?;
    let mut statements = Vec::new();
    let object = target.object.as_ref().expect("a state owner has an object");
    let (root, lifetime) = super::object_root(bindings, object, base).map_err(|reason| match reason {
        "object_not_live" => EditError::stale_selection("object"),
        reason => EditError::unsupported(reason, json!({})),
    })?;
    if let Some(lifetime) = lifetime {
        let layout = layout_at(&live.ir, &state, &lifetime).map_err(|reason| match reason {
            "object" => EditError::stale_selection("object"),
            reason => EditError::unsupported(reason, json!({})),
        })?;
        if layout.name != "u64" {
            return Err(EditError::unsupported("lifetime_type", json!({})));
        }
        statements.push(format!("if state.{lifetime} != {}u64 {{ return {OBJECT_GONE}u8; }}", object.generation));
    }
    if scope == Scope::SharedAsset {
        let Some(Owner::SharedAsset { asset, .. }) = &target.owner else { unreachable!("shared owner") };
        if let Some(named) = bindings.named_spaces.get(&object.space).and_then(|space| space.get(&object.index)) {
            let checks = named.shared_assets.get(asset).filter(|checks| !checks.is_empty())
                .ok_or_else(|| EditError::unsupported("no_owner_binding", json!({})))?;
            for check in checks {
                if !super::valid_path(&check.path) {
                    return Err(EditError::unsupported("binding_path", json!({})));
                }
                let path = join(&root, &check.path);
                let layout = layout_at(&live.ir, &state, &path).map_err(|reason| EditError::unsupported(reason, json!({})))?;
                equal_checks(&live.ir, layout, &format!("state.{path}"), &check.value, OWNER_CHANGED, &mut statements)
                    .ok_or_else(|| EditError::unsupported("value_type", json!({})))?;
            }
        }
        let material = material.expect("a material scope reads its material");
        let layout = layout_at(&live.ir, &state, &material.path).map_err(|reason| EditError::unsupported(reason, json!({})))?;
        equal_checks(&live.ir, layout, &format!("state.{}", material.path), &material.value, OWNER_CHANGED, &mut statements)
            .ok_or_else(|| EditError::unsupported("value_type", json!({})))?;
    }
    equal_checks(&live.ir, leaf, &format!("state.{place}"), &current.value, OWNER_CHANGED, &mut statements)
        .ok_or_else(|| EditError::unsupported("value_type", json!({})))?;
    statements.push(format!("state.{place} = {new};"));
    statements.push(format!("return {APPLIED}u8;"));
    let source = statements.join("\n");

    let unit = check_exec(&live.ir, &source, Some("u8")).map_err(|diagnostics| {
        EditError::new("E_INTERNAL", "the generated edit unit does not check", json!({"diagnostics": diagnostics, "source": source}))
    })?;
    let scratch = Scratch::new("observation-edit")?;
    let artifact = build_unit(&live.ir, &unit, live.platform(), &scratch.0, &BuildOptions::default()).map_err(pipeline::codegen_failure)?;
    let reply = gate.call(frames, req, guard, |nonce| client.call(
        "exec",
        json!({"so_path": artifact.so_path, "base_ir_hash": base.ir_hash, "base_generation": base.generation, "frame_guard_nonce": nonce}),
    ).map_err(EditError::from))?;
    drop(scratch);
    match reply["value"].as_u64() {
        Some(APPLIED) => {}
        Some(OBJECT_GONE) => return Err(EditError::stale_selection("object")),
        Some(OWNER_CHANGED) => return Err(EditError::stale_selection("owner")),
        _ => return Err(EditError::new("E_INTERNAL", "the edit unit returned an unknown code", json!({"reply": reply}))),
    }
    Ok(json!({
        "base": base,
        "scope": scope.name(),
        "persistence": "state",
        "source_changed": false,
        "durable": durable(client)?,
        "generation": base.generation,
        "ir_hash": base.ir_hash,
        "path": place,
        "previous": current.value,
        "value": written,
        "unit": source,
    }))
}

/// A host with a store records `commit_id` on its history entries (§8.2).
fn durable(client: &mut Client) -> Result<bool, EditError> {
    let history = client.call("history", json!({}))?;
    Ok(history["entries"].as_array().and_then(|e| e.last()).is_some_and(|e| e.get("commit_id").is_some()))
}

/// Each definition's canonical declaration text.
fn declarations(ir_json: &[u8]) -> Result<BTreeMap<Def, String>, EditError> {
    let index = build_index(ir_json).map_err(|e| EditError::new("E_INTERNAL", format!("cannot index a program: {e}"), json!({})))?;
    Ok(index.definitions().iter().map(|fact| {
        let [start, end] = fact.span;
        (fact.def.clone(), index.source().get(start as usize..end as usize).unwrap_or_default().to_string())
    }).collect())
}

/// Verify the patch, check that it changes exactly the producer, and submit it.
pub(super) fn producer_edit(client: &mut Client, base: &Base, function: &str, patch: &str,
    gate: &mut super::FrameGate, frames: &mut dyn crate::window_scene::FrameSource,
    req: &super::Request, guard: &super::Guard) -> Result<Value, EditError> {
    let live = fetch_live(client, base)?;
    let mut ctx = Ctx::new(true, None);
    let diagnostics = |ctx: &Ctx, e: crate::output::Failure| {
        let mut error = EditError::from(e);
        error.details["diagnostics"] = json!(ctx.diagnostics);
        error
    };
    let ast = pipeline::parse_bytes(&mut ctx, patch.as_bytes(), "<patch>").map_err(|e| diagnostics(&ctx, e))?;
    let parsed = pipeline::into_patch(&mut ctx, ast).map_err(|e| diagnostics(&ctx, e))?;
    let verified = pipeline::checked_patch(&mut ctx, patch.into(), live.verify(&parsed, &[])).map_err(|e| diagnostics(&ctx, e))?;
    let merged = verified.outcome.merged.as_ref().expect("verified");

    let before = declarations(&pipeline::finalize(&live.ir)?.ir_json)?;
    let after = declarations(&merged.ir_json)?;
    let changed: Vec<&Def> = after.iter().filter(|(d, text)| before.get(*d).is_some_and(|b| b != *text)).map(|(d, _)| d).collect();
    let added: Vec<&Def> = after.keys().filter(|d| !before.contains_key(*d)).collect();
    let removed: Vec<&Def> = before.keys().filter(|d| !after.contains_key(*d)).collect();
    let producer = Def { kind: DefKind::Function, name: function.into() };
    let exact = changed.len() == 1 && changed[0] == &producer;
    if !exact || !removed.is_empty() || added.iter().any(|d| d.kind != DefKind::Function) || verified.outcome.plan.is_some() {
        return Err(EditError::new(
            "E_EDIT_SCOPE_MISMATCH",
            format!("a producer edit must change exactly `{function}` and may only add functions"),
            json!({"requested": "producer", "resolved": "producer", "function": function,
                   "changed": changed, "added": added, "removed": removed, "migrates": verified.outcome.plan.is_some()}),
        ));
    }

    let scratch = Scratch::new("observation-edit")?;
    let report = pipeline::build_patch(&live, &verified, &scratch.0)?;
    let reply = gate.call(frames, req, guard, |nonce| client.call("patch", json!({
        "so_path": report.binary, "ir_hash": report.manifest.ir_hash, "base_ir_hash": base.ir_hash,
        "base_generation": base.generation, "grant": [], "note": format!("observation-guided edit of {function}"),
        "frame_guard_nonce": nonce,
    })).map_err(EditError::from))?;
    drop(scratch);
    Ok(json!({
        "base": base,
        "scope": "producer",
        "persistence": "code",
        "source_changed": true,
        "durable": durable(client)?,
        "generation": reply["new_gen"],
        "ir_hash": report.manifest.ir_hash,
        "previous": base.ir_hash,
        "changed": changed,
        "added": added,
        "owner": Owner::Producer { function: producer.clone() },
    }))
}
