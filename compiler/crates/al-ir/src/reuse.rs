//! Reuse of verified base work when a candidate program is finalized (DESIGN.md §5.6, A90).
//!
//! The canonical `ir.json` of a program is the concatenation of the wire forms of its items in
//! a fixed frame. An item that is structurally identical to an item of the verified base and
//! has the same expression type slots has the same wire form, so its bytes are copied from the
//! base's exact `ir.json`. Its body hash is copied from the base manifest only when every type
//! both programs name has the same type hash. Everything else, including the frame, the
//! manifest, the canonical source and the `ir_hash`, is computed from the current program.
use std::collections::{BTreeMap, HashMap};

use al_syntax::{FileKind, Item, ItemKind};
use serde::Serialize;

use crate::{FinalIr, Lineage, Manifest, ProgramIr, canonical, digest, finalize, from_source, item_expression_count,
    manifest, qname, render_source, wire};

/// The identity of the verifier implementation: the syntax, IR and checker sources, the lock
/// file, the Rust compiler and the build profile (see `build.rs`). Results recorded by another
/// toolchain are never reused.
pub const TOOLCHAIN: &str = env!("AGENTLANG_TOOLCHAIN_ID");

/// The verified base program that a candidate was merged from, with its exact canonical IR.
pub struct BaseIr<'a> {
    pub ir: &'a ProgramIr,
    /// `ir.json` of `ir`; its SHA-256 is the base `ir_hash`.
    pub ir_json: &'a [u8],
    pub manifest: &'a Manifest,
}

/// Work counts of one finalization.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct FinalizeReport {
    pub items: usize,
    /// Items whose wire bytes were copied from the base.
    pub items_reused: usize,
    pub bodies: usize,
    /// Function body hashes copied from the base manifest.
    pub bodies_reused: usize,
}

/// Identifies a top-level item across a base program and a candidate merged from it. Imports
/// carry no expressions and are always encoded afresh.
pub fn item_key(item: &Item) -> Option<String> {
    Some(match &item.kind {
        ItemKind::Struct(s) => format!("type {}", s.name),
        ItemKind::Enum(e) => format!("type {}", e.name),
        ItemKind::Function(f) => format!("fn {}", qname(&f.signature.name)),
        ItemKind::Extern(e) => format!("extern {}", qname(&e.signature.name)),
        ItemKind::Cell { name, .. } => format!("cell {name}"),
        ItemKind::Main(_) => "main".into(),
        ItemKind::Import(_) => return None,
    })
}

/// Rebuild a program from the canonical source and expression slots that this toolchain
/// recorded for a verified program. Unlike `parse`, the bytes are trusted by their publisher
/// and are not re-encoded for comparison; the caller binds them to the exact `ir_hash`.
pub fn rebuild(source: &str, slots: Vec<Option<String>>) -> Result<ProgramIr, String> {
    from_source(source, slots, None)
}

/// `finalize`, copying the wire form and body hash of each item unchanged from `base`.
/// The result is byte-identical to `finalize(ir, lineage)`.
pub fn finalize_reusing(ir: &ProgramIr, lineage: Option<&Lineage>, base: Option<&BaseIr>)
    -> Result<(FinalIr, FinalizeReport), String>
{
    let Some(base) = base else { return finalize(ir, lineage).map(|f| (f, FinalizeReport::default())) };
    let (FileKind::Program(items), FileKind::Program(base_items)) = (&ir.ast.kind, &base.ir.ast.kind) else {
        return finalize(ir, lineage).map(|f| (f, FinalizeReport::default()));
    };
    if ir.expression_types.iter().any(Option::is_none) { return Err("cannot finalize an untyped expression".into()); }
    let (prefix, suffix) = wire::frame(&ir.ast)?;
    let ranges = split_items(base.ir_json, &prefix, base_items.len());
    let mut by_key = HashMap::new();
    let mut slot = 0;
    for (index, item) in base_items.iter().enumerate() {
        let count = item_expression_count(item);
        if let Some(key) = item_key(item) { by_key.entry(key).or_insert((index, slot, count)); }
        slot += count;
    }
    let base_complete = slot == base.ir.expression_types.len();
    // Body hashes name types by type hash: copy them only if no shared type changed.
    let compatible = ir.types.iter().all(|(name, t)| base.ir.types.get(name).is_none_or(|b| b.type_hash == t.type_hash));

    let mut report = FinalizeReport { items: items.len(), ..FinalizeReport::default() };
    let mut ir_json = Vec::with_capacity(base.ir_json.len() + 4096);
    ir_json.extend_from_slice(&prefix);
    let mut hashes = BTreeMap::new();
    let mut invariants = 0;
    let mut slot = 0;
    for (index, item) in items.iter().enumerate() {
        let count = item_expression_count(item);
        let slots = ir.expression_types.get(slot..slot + count).ok_or("missing expression type")?;
        slot += count;
        if index != 0 { ir_json.push(b','); }
        let function = match &item.kind { ItemKind::Function(f) => Some(qname(&f.signature.name)), _ => None };
        report.bodies += usize::from(function.is_some());
        // Invariant body hashes are numbered across the cell, so the cell is always encoded.
        let reusable = base_complete && !matches!(item.kind, ItemKind::Cell { .. });
        let reused = ranges.as_ref().filter(|_| reusable).and_then(|ranges| {
            let &(j, start, n) = by_key.get(&item_key(item)?)?;
            (n == count && base_items[j] == *item && base.ir.expression_types[start..start + n] == *slots).then(|| ranges[j].clone())
        });
        match reused {
            Some(range) => {
                ir_json.extend_from_slice(&base.ir_json[range]);
                report.items_reused += 1;
                if let Some(name) = function {
                    match base.manifest.functions.get(&name).filter(|_| compatible) {
                        Some(f) => { hashes.insert(name, f.body_hash.clone()); report.bodies_reused += 1; }
                        None => wire::item_body_hashes(&wire::encode_item(item, slots, &ir.types)?, &mut invariants, &ir.types, &mut hashes)?,
                    }
                }
            }
            None => {
                let value = wire::encode_item(item, slots, &ir.types)?;
                wire::item_body_hashes(&value, &mut invariants, &ir.types, &mut hashes)?;
                ir_json.extend(canonical(&value));
            }
        }
    }
    if slot != ir.expression_types.len() { return Err("extra expression types".into()); }
    ir_json.extend_from_slice(&suffix);
    wire::validate_program_types(ir)?;
    let ir_hash = digest(&ir_json);
    let manifest = manifest::manifest(ir, &ir_hash, &hashes, lineage)?;
    hashes.retain(|name, _| !name.starts_with('@'));
    let (source, spans) = render_source(ir);
    Ok((FinalIr { ir_json, ir_hash, fn_body_hashes: hashes, manifest, source, spans }, report))
}

/// The byte ranges of the `count` items of a canonical program `ir.json` that starts with `prefix`.
fn split_items(json: &[u8], prefix: &[u8], count: usize) -> Option<Vec<std::ops::Range<usize>>> {
    let mut i = prefix.len();
    if !json.starts_with(prefix) { return None; }
    let mut ranges = Vec::with_capacity(count);
    if json.get(i) == Some(&b']') { return (count == 0).then_some(ranges); }
    loop {
        let start = i;
        let (mut depth, mut string, mut escape) = (0usize, false, false);
        loop {
            let c = *json.get(i)?;
            i += 1;
            if string {
                if escape { escape = false; } else if c == b'\\' { escape = true; } else if c == b'"' { string = false; }
                continue;
            }
            match c {
                b'"' => string = true,
                b'{' | b'[' => depth += 1,
                b'}' | b']' => { depth = depth.checked_sub(1)?; if depth == 0 { break; } }
                _ if depth == 0 => return None,
                _ => {}
            }
        }
        ranges.push(start..i);
        match json.get(i)? {
            b',' => i += 1,
            b']' => break,
            _ => return None,
        }
    }
    (ranges.len() == count).then_some(ranges)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lowered(src: &str) -> ProgramIr {
        let ast = al_syntax::parse_program(src, "t.al").0.expect("parses");
        let (ir, errors) = crate::lower(ast);
        assert!(errors.is_empty(), "{errors:?}");
        ir
    }

    #[test]
    fn split_items_finds_each_top_level_item() {
        let json = br#"{"agentlang":"ir/v1","tree":{"kind":{"program":[{"a":"x]"},{"b":[1,{"c":"\""}]}]}}}"#;
        let prefix = br#"{"agentlang":"ir/v1","tree":{"kind":{"program":["#;
        let ranges = split_items(json, prefix, 2).unwrap();
        assert_eq!(&json[ranges[0].clone()], br#"{"a":"x]"}"#);
        assert_eq!(&json[ranges[1].clone()], br#"{"b":[1,{"c":"\""}]}"#);
        assert!(split_items(json, prefix, 3).is_none());
        assert!(split_items(b"{}", prefix, 0).is_none());
    }

    #[test]
    fn item_keys_identify_declarations() {
        let ir = lowered("struct S { x: i64 }\nfn f() -> i64 { return 1; }");
        let FileKind::Program(items) = &ir.ast.kind else { unreachable!() };
        assert_eq!(items.iter().map(item_key).collect::<Vec<_>>(), [Some("type S".to_string()), Some("fn f".to_string())]);
    }
}
