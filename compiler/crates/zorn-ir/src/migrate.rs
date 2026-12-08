use zorn_syntax::*;
use zorn_syntax::diag::Fix;
use serde_json::json;
use std::collections::BTreeMap;
use crate::{ProgramIr, diagnostic, walk};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MigrateFn {
    pub decl: PatchItem,
    pub from_type_hash: String,
    pub to_type_hash: String,
    /// Full old identities for qualified mentions, including match patterns and local types.
    pub old_types: BTreeMap<String, String>,
    pub expression_types: Vec<Option<String>>,
}

pub fn lower_migrate(decl: &PatchItem, new: &ProgramIr, old: &ProgramIr)
    -> (Option<MigrateFn>, Vec<Diagnostic>)
{
    let PatchItemKind::Migrate { old: from, new: to, body, .. } = &decl.kind else {
        return (None, vec![diagnostic("E_MIGRATE_ONLY_SYNTAX", &decl.span, "expected a migrate declaration")]);
    };
    let mut resolved = BTreeMap::new();
    let mut diagnostics = Vec::new();
    let mut resolve = |n: &NamedType, span: &Span| {
        let id = old.types.get(&n.name).map(|t| &t.type_hash);
        let prefix = n.hash.as_deref().unwrap_or("");
        let (code, message) = if let Some(id) = id {
            if !prefix.is_empty() && id.starts_with(prefix) {
                resolved.insert(n.name.clone(), id.clone());
                return;
            }
            ("E_PATCH_HASH_MISMATCH", format!("{}#{prefix} does not match the base definition", n.name))
        } else {
            ("E_MIGRATE_UNKNOWN_TYPE", format!("no type {} in the base program", n.name))
        };
        let mut d = diagnostic(code, span, message);
        d.details = json!({"type":n.name, "expected":id, "actual":prefix});
        if let Some(id) = id && !prefix.is_empty() && span.end.checked_sub(span.start) == Some(prefix.len() + 1) {
            d.fixes.push(Fix { span: span.clone(), replacement: format!("#{id}"), description: "Use the base program's type hash".into() });
        }
        diagnostics.push(d);
    };
    resolve(from, decl.part(0).unwrap_or(&decl.span));
    let mut expression_types = Vec::new();
    walk::block(body, &mut |event| match event {
        walk::Event::Expr(_) => expression_types.push(None),
        walk::Event::Old(n, span) if n.hash.is_some() => resolve(n, span),
        walk::Event::Type(mut t) => loop {
            match &t.kind {
                TypeKind::Named(n) => {
                    if let Some(hash) = &n.hash {
                        let len = hash.len() + 1;
                        let span = Span { start: t.span.end.saturating_sub(len), line: t.span.end_line,
                            col: t.span.end_col.saturating_sub(len), ..t.span.clone() };
                        resolve(n, &span);
                    }
                    break;
                }
                TypeKind::Array(child, _) | TypeKind::Arena(child) | TypeKind::Seq(child)
                | TypeKind::Option(child) | TypeKind::Handle(child) => t = child,
                _ => break,
            }
        },
        _ => {}
    });
    let target = new.types.get(to);
    if target.is_none() {
        let mut d = diagnostic("E_UNKNOWN_TYPE", &decl.span, format!("no target type {to} in the merged program"));
        d.details = json!({"type":to});
        diagnostics.push(d);
    }
    if !diagnostics.is_empty() {
        diagnostics.sort_by_key(|d| d.span.start);
        return (None, diagnostics);
    }
    let mut resolved_decl = decl.clone();
    if let PatchItemKind::Migrate { body, .. } = &mut resolved_decl.kind {
        new.resolve_block_calls(body);
    }
    (Some(MigrateFn { decl:resolved_decl, from_type_hash:resolved[&from.name].clone(),
        to_type_hash:target.unwrap().type_hash.clone(), old_types:resolved, expression_types }), diagnostics)
}
