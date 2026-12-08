//! Module visibility of a composed or single-file program (DESIGN.md §10.6.6).
//!
//! A declaration named `m::x` belongs to module `m`; every other declaration belongs to the root.
//! An item may refer to a declaration of another module only when that declaration is `pub`, and
//! root declarations are never visible inside a module, so a library cannot depend on the program
//! that imports it.
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

use zorn_ir::ProgramIr;
use zorn_syntax::{Block, Diagnostic, FileKind, Item, ItemKind, PatchItem, PatchItemKind, Reference, Span, Type, TypeKind, module_of, module_names,
    visit_block_references, visit_references};
use serde_json::json;

use crate::error;

struct Declaration<'a> {
    module: Option<&'a str>,
    public: bool,
}

/// The module and name of a declaration item, and whether it is `pub`.
fn declaration(item: &Item) -> Option<(&str, bool)> {
    Some(match &item.kind {
        ItemKind::Struct(s) => (&s.name, s.public),
        ItemKind::Enum(e) => (&e.name, e.public),
        ItemKind::Function(f) if f.signature.name.member.is_none() => (&f.signature.name.name, f.public),
        _ => return None,
    })
}

pub fn check_modules(ir: &ProgramIr) -> Vec<Diagnostic> {
    let FileKind::Program(items) = &ir.ast.kind else { return Vec::new() };
    let mut out = Vec::new();
    let modules = module_names(items);
    let mut declarations = HashMap::new();
    for item in items {
        match &item.kind {
            ItemKind::Import(name) => out.push(error("E_IMPORT_MISSING", item.diagnostic_span(),
                format!("import {name}; needs a project that lists library {name}; a single file imports nothing"),
                json!({"module": name, "available": []}))),
            ItemKind::Function(f) if f.public && f.signature.name.member.is_some() => out.push(pub_outside(item)),
            _ => {}
        }
        let root_name = match &item.kind {
            ItemKind::Cell { name, .. } => Some(name.as_str()),
            ItemKind::Extern(e) => Some(e.signature.name.name.as_str()),
            _ => declaration(item).map(|(name, _)| name).filter(|name| module_of(name).is_none()),
        };
        if let Some(name) = root_name && modules.contains_key(name) {
            out.push(error("E_DUPLICATE_DEF", item.diagnostic_span(),
                format!("{name} is also the name of a module"), json!({"name": name, "module": name})));
        }
        let Some((name, public)) = declaration(item) else {
            let name = match &item.kind {
                ItemKind::Function(f) => Cow::Owned(zorn_ir::qname(&f.signature.name)),
                ItemKind::Extern(e) => Cow::Borrowed(e.signature.name.name.as_str()),
                _ => continue,
            };
            declarations.insert(name, Declaration { module: None, public: false });
            continue;
        };
        let module = module_of(name);
        if public && module.is_none() { out.push(pub_outside(item)); }
        declarations.insert(Cow::Borrowed(name), Declaration { module, public });
    }
    if modules.is_empty() && out.is_empty() { return out; }
    for item in items {
        let from = declaration(item).and_then(|(name, _)| module_of(name));
        visit_references(item, |name, _, span| {
            let Some(target) = declarations.get(name) else { return };
            if target.module == from || (target.module.is_some() && target.public) { return; }
            out.push(private(name, target.module, from, span));
        });
        // A public declaration exposes only types that its importers can name.
        let exposed: Vec<&Type> = match &item.kind {
            ItemKind::Struct(s) if s.public => s.fields.iter().map(|f| &f.kind.1).collect(),
            ItemKind::Enum(e) if e.public => e.variants.iter().filter_map(|v| v.kind.payload()).collect(),
            ItemKind::Function(f) if f.public => f.signature.params.iter().map(|p| &p.ty).chain(&f.signature.ret).collect(),
            _ => continue,
        };
        for ty in exposed {
            named_types(ty, &mut |name, span| {
                if let Some(target) = declarations.get(name) && target.module == from && !target.public {
                    let mut d = private(name, target.module, None, span);
                    d.message = format!("Public {} exposes the private type {name}", declaration(item).map_or("", |(n, _)| n));
                    d.details["exposed_by"] = declaration(item).map(|(n, _)| n).into();
                    out.push(d);
                }
            });
        }
    }
    out
}

/// Live units are checked in the root scope, including their explicit result annotation.
pub(crate) fn check_unit_visibility(items: &[Item], block: &mut Block, result: Option<&Type>) -> Vec<Diagnostic> {
    let hidden = private_names(items);
    let mut out = Vec::new();
    if !hidden.is_empty() {
        let mut check = |name: &str, span: &Span| {
            if hidden.contains(name) { out.push(private(name, module_of(name), None, span)); }
        };
        visit_block_references(block, |name, _, span| check(name, span));
        if let Some(ty) = result { named_types(ty, &mut check); }
    }
    out
}

fn private_names(items: &[Item]) -> HashSet<&str> {
    items.iter().filter_map(declaration)
        .filter_map(|(name, public)| (!public && module_of(name).is_some()).then_some(name)).collect()
}

/// A migration names current declarations by default and base declarations through a hash.
pub(crate) fn check_migration_visibility(old: &ProgramIr, new: &ProgramIr, decl: &mut PatchItem) -> Vec<Diagnostic> {
    let current = private_names(crate::program_items(new));
    let base = private_names(crate::program_items(old));
    let mut out = Vec::new();
    if current.is_empty() && base.is_empty() { return out; }
    let mut check = |name: &str, kind: Reference, span: &Span| {
        let hidden = if kind == Reference::HistoricalType { &base } else { &current };
        if hidden.contains(name) { out.push(private(name, module_of(name), None, span)); }
    };
    if let PatchItemKind::Migrate { old, new, .. } = &decl.kind {
        check(&old.name, Reference::HistoricalType, decl.part(1).unwrap_or(&decl.span));
        check(new, Reference::Type, decl.part(2).unwrap_or(&decl.span));
    }
    if let PatchItemKind::Migrate { body, .. } = &mut decl.kind { visit_block_references(body, &mut check); }
    out
}

fn named_types<'a>(ty: &'a Type, f: &mut impl FnMut(&'a str, &'a Span)) {
    match &ty.kind {
        TypeKind::Named(named) => f(&named.name, &ty.span),
        TypeKind::Array(inner, _) | TypeKind::Arena(inner) | TypeKind::Seq(inner) | TypeKind::Handle(inner) | TypeKind::Option(inner) => named_types(inner, f),
        TypeKind::Primitive(_) | TypeKind::Str | TypeKind::Bytes | TypeKind::String => {}
    }
}

fn private(name: &str, module: Option<&str>, from: Option<&str>, span: &Span) -> Diagnostic {
    let message = match module {
        Some(module) => format!("{name} is private to module {module}; declare it pub to use it outside the module"),
        None => format!("{name} belongs to the root program and is not visible inside module {}", from.unwrap_or("")),
    };
    error("E_PRIVATE_ITEM", span, message, json!({"name": name, "module": module, "from": from}))
}

fn pub_outside(item: &Item) -> Diagnostic {
    error("E_MODULE_ITEM", item.diagnostic_span(), "pub marks only declarations of a module (named module::item)",
        json!({"module": null, "item": "pub"}))
}
