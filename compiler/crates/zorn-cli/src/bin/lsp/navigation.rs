//! Editor projections of compiler-owned AST, reference and expression-type information.
use std::collections::BTreeMap;
use serde_json::{Value, json};
use zorn_syntax::{CellMemberKind, ExprKind, FileKind, Item, ItemKind, Reference, Span, Token, TokenKind};
use super::{text, workspace::Snapshot};

struct Definition {
    name: String,
    kind: u8,
    selection: Span,
    hover: String,
}
struct Link { span: Span, target: Span }
struct Typed { span: Span, ty: String }

pub struct Navigation {
    definitions: Vec<Definition>,
    links: Vec<Link>,
    typed: Vec<Typed>,
}

impl Navigation {
    pub fn build(snapshot: &Snapshot) -> Self {
        let mut result = Self { definitions: Vec::new(), links: Vec::new(), typed: Vec::new() };
        let Some(ir) = &snapshot.ir else { return result };
        let FileKind::Program(items) = &ir.ast.kind else { return result };
        let mut tokens = BTreeMap::new();
        for (label, uri) in &snapshot.labels {
            if let Some(doc) = snapshot.documents.get(uri) {
                let (lexed, _) = zorn_syntax::lex(&doc.text, label);
                tokens.insert(label.clone(), lexed.into_iter().filter(|t| !matches!(t.kind, TokenKind::Comment(_))).collect::<Vec<_>>());
            }
        }
        for item in items { result.define(item); }
        let mut names: BTreeMap<String, Vec<usize>> = BTreeMap::new();
        for (index, definition) in result.definitions.iter().enumerate() {
            names.entry(definition.name.clone()).or_default().push(index);
        }
        for item in items {
            zorn_syntax::visit_references(item, |name, kind, span| {
                if kind == Reference::HistoricalType { return; }
                let Some([index]) = names.get(name).map(Vec::as_slice) else { return };
                let Some(file_tokens) = tokens.get(span.file.as_ref()) else { return };
                if let Some(site) = reference_span(file_tokens, span, name) {
                    result.links.push(Link { span: site, target: result.definitions[*index].selection.clone() });
                }
            });
        }
        let mut slot = 0;
        let mut field_links = Vec::new();
        for item in items {
            let mut add_type = |expr: &zorn_syntax::Expr| {
                if let Some(Some(ty)) = ir.expression_types.get(slot) {
                    result.typed.push(Typed { span: expr.span.clone(), ty: ty.clone() });
                }
                // In the compiler's preorder the field's base is the next expression slot.
                if let ExprKind::Field(base, field) = &expr.kind
                    && let Some(Some(ty)) = ir.expression_types.get(slot + 1)
                    && let Some([index]) = names.get(&format!("{ty}.{field}")).map(Vec::as_slice)
                    && let Some(file_tokens) = tokens.get(expr.span.file.as_ref())
                    && let Some(token) = file_tokens[file_tokens.partition_point(|token| token.span.start < base.span.end)..]
                        .iter().take_while(|token| token.span.end <= expr.span.end)
                        .find(|token| matches!(&token.kind, TokenKind::Ident(name) if name == field)) {
                    field_links.push(Link { span: token.span.clone(), target: result.definitions[*index].selection.clone() });
                }
                slot += 1;
            };
            match &item.kind {
                ItemKind::Function(function) => zorn_ir::visit_block_exprs(&function.body, &mut add_type),
                ItemKind::Main(block) => zorn_ir::visit_block_exprs(block, &mut add_type),
                ItemKind::Cell { members, .. } => for member in members {
                    if let CellMemberKind::Invariant(expr) = &member.kind { zorn_ir::visit_exprs(expr, &mut add_type); }
                },
                _ => {}
            }
            match &item.kind {
                ItemKind::Function(function) => {
                    local::function(item, function, &mut result.links, &mut result.typed);
                }
                ItemKind::Main(block) => {
                    local::block(block, &mut result.links, &mut result.typed);
                }
                _ => {}
            }
        }
        result.links.extend(field_links);
        result
    }

    fn define(&mut self, item: &Item) {
        let focus = item.diagnostic_span().clone();
        let (name, kind, hover) = match &item.kind {
            ItemKind::Struct(s) => (s.name.clone(), 23, format!("struct {}", s.name)),
            ItemKind::Enum(e) => (e.name.clone(), 10, format!("enum {}", e.name)),
            ItemKind::Cell { name, members } => {
                let caps = members.iter().find_map(|m| match &m.kind { CellMemberKind::Caps(c) => Some(c.join(", ")), _ => None }).unwrap_or_default();
                (name.clone(), 5, format!("cell {name} caps [{caps}]"))
            }
            ItemKind::Function(f) => (zorn_ir::qname(&f.signature.name), if f.signature.name.member.is_some() {6} else {12}, zorn_ir::signature(&f.signature)),
            ItemKind::Extern(e) => (zorn_ir::qname(&e.signature.name), 12, zorn_ir::signature(&e.signature)),
            ItemKind::Main(_) | ItemKind::Import(_) => return,
        };
        self.definitions.push(Definition { name: name.clone(), kind, selection: focus, hover });
        match &item.kind {
            ItemKind::Struct(s) => for field in &s.fields {
                self.definitions.push(Definition { name: format!("{name}.{}", field.kind.0), kind: 8,
                    selection: field.diagnostic_span().clone(), hover: format!("{}: {}", field.kind.0, zorn_ir::type_name(&field.kind.1)) });
            },
            ItemKind::Enum(e) => for variant in &e.variants {
                self.definitions.push(Definition { name: format!("{name}::{}", variant.kind.name()), kind: 22,
                    selection: variant.diagnostic_span().clone(), hover: format!("{name}::{}", variant.kind.name()) });
            },
            _ => {}
        }
    }

    pub fn symbols(&self, snapshot: &Snapshot, uri: Option<&str>, query: &str) -> Value {
        let canonical = uri.and_then(text::uri_path).map(|p| text::uri(&p));
        let query = query.to_lowercase();
        let mut rows = Vec::new();
        for def in &self.definitions {
            let Some(doc) = snapshot.by_label(&def.selection.file) else { continue };
            if uri.is_some() && canonical.as_ref() != Some(&doc.uri) { continue; }
            if !def.name.to_lowercase().contains(&query) { continue; }
            rows.push(json!({"name":def.name,"kind":def.kind,
                "location":{"uri":doc.uri,"range":text::range(&doc.text, def.selection.start, def.selection.end)}}));
        }
        Value::Array(rows)
    }

    pub fn definition(&self, snapshot: &Snapshot, uri: &str, position: &Value) -> Value {
        let Some((doc, offset)) = position_in(snapshot, uri, position) else { return Value::Null };
        let span = self.links.iter().filter(|link| in_span(snapshot, &link.span, &doc.uri, offset))
            .min_by_key(|link| link.span.end.saturating_sub(link.span.start)).map(|l| &l.target)
            .or_else(|| self.definitions.iter().find(|def| in_span(snapshot, &def.selection, &doc.uri, offset)).map(|d| &d.selection));
        span.and_then(|span| location(snapshot, span)).unwrap_or(Value::Null)
    }

    pub fn hover(&self, snapshot: &Snapshot, uri: &str, position: &Value) -> Value {
        let Some((doc, offset)) = position_in(snapshot, uri, position) else { return Value::Null };
        let def = self.definitions.iter().find(|def| in_span(snapshot, &def.selection, &doc.uri, offset))
            .or_else(|| self.links.iter().filter(|link| in_span(snapshot, &link.span, &doc.uri, offset))
                .min_by_key(|link| link.span.end.saturating_sub(link.span.start))
                .and_then(|link| self.definitions.iter().find(|def| def.selection == link.target)));
        if let Some(def) = def {
            return json!({"contents":{"kind":"plaintext","value":def.hover}});
        }
        if let Some(typed) = self.typed.iter().filter(|typed| in_span(snapshot, &typed.span, &doc.uri, offset))
            .min_by_key(|typed| typed.span.end.saturating_sub(typed.span.start)) {
            return json!({"contents":{"kind":"plaintext","value":typed.ty},
                "range":text::range(&doc.text, typed.span.start, typed.span.end)});
        }
        Value::Null
    }
}

fn position_in<'a>(snapshot: &'a Snapshot, uri: &str, position: &Value) -> Option<(&'a super::workspace::Document, usize)> {
    let doc = snapshot.document(uri)?;
    Some((doc, text::offset(&doc.text, position)?))
}

fn in_span(snapshot: &Snapshot, span: &Span, uri: &str, offset: usize) -> bool {
    snapshot.by_label(&span.file).is_some_and(|doc| doc.uri == uri) && span.start <= offset && offset < span.end
}

fn location(snapshot: &Snapshot, span: &Span) -> Option<Value> {
    let doc = snapshot.by_label(&span.file)?;
    Some(json!({"uri":doc.uri,"range":text::range(&doc.text, span.start, span.end)}))
}

// Reference visitor spans may include an entire call or literal. Restrict the site to its leading
// name tokens so a click on an argument never resolves to the enclosing function.
fn reference_span(tokens: &[Token], span: &Span, name: &str) -> Option<Span> {
    let mut i = tokens.partition_point(|token| token.span.start < span.start);
    let first = tokens.get(i)?;
    if first.span.start >= span.end { return None; }
    let mut parts = Vec::new();
    let mut last = None;
    loop {
        let token = tokens.get(i)?;
        let TokenKind::Ident(part) = &token.kind else { break };
        if token.span.end > span.end { break; }
        parts.push(part.as_str());
        last = Some(token);
        i += 1;
        if !matches!(tokens.get(i).map(|t| &t.kind), Some(TokenKind::ColonColon | TokenKind::Dot)) { break; }
        i += 1;
    }
    let wanted: Vec<_> = name.split([ ':', '.' ]).filter(|s| !s.is_empty()).collect();
    let mut end = None;
    for count in 1..=parts.len() {
        if wanted.ends_with(&parts[..count]) {
            // Locate the end of the matched component without including a variant suffix.
            let mut j = tokens.partition_point(|token| token.span.start < span.start);
            for _ in 1..count { j += 2; }
            end = tokens.get(j);
        }
    }
    let end = end.or_else(|| {
        // A module-local spelling may omit its module prefix.
        (parts.len() == 1 && wanted.last() == parts.first()).then_some(last?)
    })?;
    Some(Span { end: end.span.end, end_line: end.span.end_line, end_col: end.span.end_col, ..first.span.clone() })
}

#[path = "navigation/local.rs"]
mod local;
