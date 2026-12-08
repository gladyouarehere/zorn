//! Derive a patch from two checked complete programs without losing source trivia.
use std::collections::BTreeMap;

use zorn_ir::{FinalIr, ProgramIr, finalize, qname, visit_block_exprs, visit_exprs};
use zorn_syntax::{CellMember, CellMemberKind, Diagnostic, FileKind, Item, ItemKind, Node, Patch,
    PatchDecl, PatchItem, PatchItemKind, Removal, Span};
use serde_json::json;

use crate::error;

#[derive(Debug)]
pub struct DerivedPatch {
    pub patch: Patch,
    pub changed: Vec<String>,
    pub added: Vec<String>,
    pub removed: Vec<String>,
}

/// The ordinary patch verifier still owns capability checks and migration planning.
/// Call [`check_exact`] on its output before using the patch.
pub fn derive_patch(live: &ProgramIr, edited: &ProgramIr, migrations: &[PatchItem])
    -> Result<DerivedPatch, Vec<Diagnostic>>
{
    let internal = |message| vec![error("E_INTERNAL", &edited.ast.span, message, json!({}))];
    let old = items(live).map_err(internal)?;
    let new = items(edited).map_err(internal)?;
    // A run-once program exits after its main block: there is no running cell to patch (§10.6.1).
    if let Some(block) = zorn_ir::main_block(old).or_else(|| zorn_ir::main_block(new)) {
        return Err(vec![run_once_patch(&block.span, zorn_ir::main_block(new).map(|_| zorn_ir::RUN_ONCE_CELL))]);
    }
    let (old_cell, expected, before) = cell(old).map_err(internal)?;
    let (new_cell, name, after) = cell(new).map_err(internal)?;
    if expected != name {
        return Err(vec![error("E_PATCH_CELL_MISMATCH", new_cell.diagnostic_span(), "Edited source names a different cell",
            json!({"expected":expected,"actual":name}))]);
    }
    let unsupported = |span, edit, message| error("E_APPLY_UNREPRESENTABLE", span, message, json!({"edit":edit}));
    let mut diagnostics = Vec::new();
    if new_cell.trivia != old_cell.trivia {
        diagnostics.push(unsupported(new_cell.diagnostic_span(), "cell_comments",
            "A patch cannot edit cell declaration comments; keep them unchanged or put new comments on a cell member"));
    }

    let mut old_caps = caps(before);
    let mut new_caps = caps(after);
    let old_cap = old_caps.next_back();
    let new_cap = new_caps.next_back();
    // Patch merge can append a caps member or replace the last one, but not remove one.
    if (old_cap.is_some() && new_cap.is_none()) || old_caps.ne(new_caps) {
        diagnostics.push(unsupported(new_cell.diagnostic_span(), "caps_members",
            "A patch cannot remove caps members or edit earlier ones; keep them and edit only the last caps member (use caps: []; for an empty ceiling)"));
    }
    if edited.ast.trivia != live.ast.trivia {
        let file = &edited.ast.span;
        let eof = Span { start: file.end, line: file.end_line, col: file.end_col, ..file.clone() };
        diagnostics.push(unsupported(&eof, "file_footer",
            "A patch cannot edit file footer comments; keep the footer unchanged or put new comments on a definition"));
    }
    if !diagnostics.is_empty() { return Err(diagnostics); }

    let base = finalize(live, None).map_err(internal)?;
    let target = finalize(edited, None).map_err(internal)?;
    let mut edits = Vec::new();
    let mut changed = Vec::new();
    let mut added = Vec::new();
    let mut removed = Vec::new();
    let mut old_defs: BTreeMap<_, _> = old.iter().filter(|item| !matches!(item.kind, ItemKind::Cell { .. } | ItemKind::Main(_) | ItemKind::Import(_)))
        .map(|item| (item_name(item), item)).collect();

    for item in new.iter().filter(|item| !matches!(item.kind, ItemKind::Cell { .. } | ItemKind::Main(_) | ItemKind::Import(_))) {
        let key = item_name(item);
        let previous = old_defs.remove(&key);
        if let Some(previous) = previous {
            let same_hashes = match &item.kind {
                ItemKind::Struct(_) | ItemKind::Enum(_) => {
                    live.types.get(&key).map(|t| &t.type_hash) == edited.types.get(&key).map(|t| &t.type_hash)
                }
                ItemKind::Function(_) | ItemKind::Extern(_) => {
                    live.signatures.get(&key) == edited.signatures.get(&key)
                        && base.fn_body_hashes.get(&key) == target.fn_body_hashes.get(&key)
                }
                ItemKind::Cell { .. } | ItemKind::Main(_) | ItemKind::Import(_) => unreachable!(),
            };
            if same_hashes && item == previous { continue; }
            changed.push(key);
        } else {
            added.push(key);
        }
        let kind = match &item.kind {
            ItemKind::Struct(decl) => PatchItemKind::Struct(decl.clone()),
            ItemKind::Enum(decl) => PatchItemKind::Enum(decl.clone()),
            ItemKind::Function(decl) => PatchItemKind::Function(decl.clone()),
            ItemKind::Extern(decl) => PatchItemKind::Extern(decl.clone()),
            ItemKind::Cell { .. } | ItemKind::Main(_) | ItemKind::Import(_) => unreachable!(),
        };
        edits.push(located(item, kind));
    }

    for (key, item) in old_defs {
        let kind = match &item.kind {
            ItemKind::Struct(_) => Removal::Struct(key.clone()),
            ItemKind::Enum(_) => Removal::Enum(key.clone()),
            ItemKind::Function(decl) => Removal::Function(decl.signature.name.clone()),
            ItemKind::Extern(_) => Removal::Extern(key.clone()),
            ItemKind::Cell { .. } | ItemKind::Main(_) | ItemKind::Import(_) => unreachable!(),
        };
        edits.push(synthetic(&item.span, PatchItemKind::Remove(kind)));
        removed.push(key);
    }

    let changed_cap = new_cap.filter(|_| old_cap != new_cap);
    let changed_invariants = base.manifest.invariants != target.manifest.invariants
        || invariants(before).ne(invariants(after));
    let old_state = state(before);
    for member in after {
        let changed = match &member.kind {
            CellMemberKind::State(_) => Some(member) != old_state,
            CellMemberKind::Caps(_) => changed_cap.is_some_and(|cap| std::ptr::eq(cap, member)),
            CellMemberKind::Invariant(_) => changed_invariants,
        };
        if changed { edits.push(located(member, PatchItemKind::Member(member.kind.clone()))); }
    }
    if changed_invariants && invariants(after).next().is_none() {
        edits.push(synthetic(&new_cell.span, PatchItemKind::Remove(Removal::Invariants)));
    }

    if edits.is_empty() && migrations.is_empty() {
        return Err(vec![error("E_PATCH_NOOP", &edited.ast.span, "Edited source changes no definitions or cell members and no migration was supplied",
            json!({"ir_hash":base.ir_hash}))]);
    }
    if let Some(item) = migrations.iter().find(|item| !matches!(item.kind, PatchItemKind::Migrate { .. })) {
        return Err(vec![error("E_INTERNAL", &item.span, "Expected a migrate block", json!({}))]);
    }
    edits.extend_from_slice(migrations);
    let patch = synthetic(&edited.ast.span, PatchDecl { name: name.into(), base: base.ir_hash, items: edits });
    Ok(DerivedPatch { patch, changed, added, removed })
}

/// The merge can retain the base's order and append additions rather than reproducing the
/// edited order. Only top-level positions and interleaving distinct cell member kinds may differ.
pub fn check_exact(merged: &FinalIr, edited: &ProgramIr) -> Result<bool, String> {
    if merged.ir_json == zorn_ir::emit(edited)? { return Ok(false); }
    let merged = zorn_ir::parse(&merged.ir_json)?;
    if merged.ast.trivia != edited.ast.trivia { return Err("Merged file comments differ".into()); }
    let mut actual: BTreeMap<_, _> = typed_items(&merged)?.map(|(item, types)| (item_name(item), (item, types))).collect();
    for (item, types) in typed_items(edited)? {
        let name = item_name(item);
        let Some((other, other_types)) = actual.remove(&name) else { return Err(format!("Merge omitted {name}")); };
        let same = match (&item.kind, &other.kind) {
            (ItemKind::Cell { members: a, .. }, ItemKind::Cell { members: b, .. }) => {
                item.trivia == other.trivia && state(a) == state(b) && caps(a).eq(caps(b))
                    && invariants(a).eq(invariants(b))
            }
            _ => item == other,
        };
        if !same || types != other_types { return Err(format!("Merged definition of {name} differs from the edit")); }
    }
    if let Some(name) = actual.keys().next() { return Err(format!("Merge retained unexpected definition {name}")); }
    Ok(true)
}

fn located<T, U>(node: &Node<T>, kind: U) -> Node<U> {
    Node { kind, span: node.span.clone(), focus: node.focus.clone(), cap_locations: node.cap_locations.clone(),
        parts: node.parts.clone(), trivia: node.trivia.clone() }
}

fn synthetic<T>(span: &Span, kind: T) -> Node<T> {
    Node { kind, span: span.clone(), focus: None, cap_locations: None, parts: None, trivia: Default::default() }
}

fn items(ir: &ProgramIr) -> Result<&[Item], String> {
    match &ir.ast.kind {
        FileKind::Program(items) => Ok(items),
        FileKind::Patch(_) => Err("Expected a checked complete program".into()),
    }
}

/// `E_PATCH_CELL_MISMATCH` for a patch whose base or result is a run-once program.
pub(crate) fn run_once_patch(span: &Span, actual: Option<&str>) -> Diagnostic {
    error("E_PATCH_CELL_MISMATCH", span, "A run-once program has no running cell to patch; run the edited program instead",
        json!({"expected": null, "actual": actual, "run_once": true}))
}

fn cell(items: &[Item]) -> Result<(&Item, &str, &[CellMember]), String> {
    items.iter().find_map(|item| match &item.kind {
        ItemKind::Cell { name, members } => Some((item, name.as_str(), members.as_slice())),
        _ => None,
    }).ok_or_else(|| "Expected a checked program with a cell".into())
}

fn item_name(item: &Item) -> String {
    match &item.kind {
        ItemKind::Struct(decl) => decl.name.clone(),
        ItemKind::Enum(decl) => decl.name.clone(),
        ItemKind::Function(decl) => qname(&decl.signature.name),
        ItemKind::Extern(decl) => qname(&decl.signature.name),
        ItemKind::Cell { name, .. } => name.clone(),
        ItemKind::Main(_) => zorn_ir::MAIN_BLOCK.into(),
        ItemKind::Import(name) => format!("import {name}"),
    }
}

fn state(members: &[CellMember]) -> Option<&CellMember> {
    members.iter().find(|member| matches!(member.kind, CellMemberKind::State(_)))
}

fn caps(members: &[CellMember]) -> impl DoubleEndedIterator<Item = &CellMember> {
    members.iter().filter(|member| matches!(member.kind, CellMemberKind::Caps(_)))
}

fn invariants(members: &[CellMember]) -> impl Iterator<Item = &CellMember> {
    members.iter().filter(|member| matches!(member.kind, CellMemberKind::Invariant(_)))
}

// Expression slots follow source order, so compare them with their declaration after reordering.
fn typed_items(ir: &ProgramIr) -> Result<impl Iterator<Item = (&Item, &[Option<String>])>, String> {
    let mut types = ir.expression_types.as_slice();
    Ok(items(ir)?.iter().map(move |item| {
        let mut count = 0;
        match &item.kind {
            ItemKind::Function(fun) => visit_block_exprs(&fun.body, |_| count += 1),
            ItemKind::Cell { members, .. } => for member in members {
                if let CellMemberKind::Invariant(expr) = &member.kind { visit_exprs(expr, |_| count += 1); }
            },
            _ => {}
        }
        let (here, rest) = types.split_at(count);
        types = rest;
        (item, here)
    }))
}
