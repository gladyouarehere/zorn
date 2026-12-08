use std::collections::BTreeMap;
use zorn_syntax::*;
use serde_json::json;
use crate::{BYTES, STRING, ProgramIr, TypeTable, diagnostic, hash, layout, walk, wire};

pub fn qname(q: &QName) -> String {
    match &q.member { Some(m) => format!("{}.{m}", q.name), None => q.name.clone() }
}

pub(crate) fn mode(m: Mode) -> &'static str {
    match m { Mode::Value => "value", Mode::In => "in", Mode::InOut => "inout", Mode::Move => "move" }
}

pub fn type_name(ty: &Type) -> String {
    match &ty.kind {
        TypeKind::Primitive(p) => p.spelling().into(), TypeKind::Str => "str".into(),
        TypeKind::Named(n) => match &n.hash { Some(h) => format!("{}#{h}", n.name), None => n.name.clone() },
        TypeKind::Array(t, n) => {
            let base = match n.radix { Radix::Binary => 2, Radix::Decimal => 10, Radix::Hex => 16 };
            let length = u64::from_str_radix(&n.digits, base).map(|v| v.to_string()).unwrap_or_else(|_| n.digits.clone());
            format!("[{}; {length}]", type_name(t))
        }
        TypeKind::Arena(t) => format!("Arena<{}>", type_name(t)),
        TypeKind::Seq(t) => format!("Seq<{}>", type_name(t)),
        TypeKind::Bytes => BYTES.into(),
        TypeKind::String => STRING.into(),
        TypeKind::Handle(t) => format!("Handle<{}>", type_name(t)),
        TypeKind::Option(t) => format!("Option<{}>", type_name(t)),
    }
}

pub fn signature(s: &Signature) -> String {
    let mut params = Vec::with_capacity(s.params.len());
    for p in &s.params {
        let ty = type_name(&p.ty);
        params.push(if p.mode == Mode::Value { ty } else { format!("{} {ty}", mode(p.mode)) });
    }
    let mut caps = s.caps.clone().unwrap_or_default();
    caps.sort();
    let caps = if caps.is_empty() { String::new() } else { format!(" caps [{}]", caps.join(", ")) };
    format!("fn {}({}){caps} -> {}", qname(&s.name), params.join(", "), s.ret.as_ref().map(type_name).as_deref().unwrap_or("void"))
}

pub(crate) fn type_id(types: &TypeTable, name: &str) -> Option<String> {
    if matches!(name, "str" | "void") { Some(layout::scalar_hash(name)) }
    else { types.get(name).map(|t| t.type_hash.clone()) }
}

fn signature_hash(s: &Signature, types: &TypeTable) -> Option<String> {
    let mut params = Vec::with_capacity(s.params.len());
    for p in &s.params {
        params.push(json!({"mode":mode(p.mode), "type_hash":type_id(types, &type_name(&p.ty))?}));
    }
    let mut caps = s.caps.clone().unwrap_or_default();
    caps.sort();
    Some(hash(&json!({"zorn":"fn-sig/v1", "name":qname(&s.name), "params":params,
        "return": type_id(types, &s.ret.as_ref().map(type_name).unwrap_or_else(|| "void".into()))?, "caps":caps})))
}

pub fn lower(mut ast: Program) -> (ProgramIr, Vec<Diagnostic>) {
    // `m::f(e)` is a call when the program declares function `m::f` (DESIGN.md §10.6.6).
    zorn_syntax::resolve_module_calls(&mut ast);
    let mut diagnostics = Vec::new();
    let types = layout::layouts(&ast, &mut diagnostics);
    let mut signatures = BTreeMap::new();
    let mut names = BTreeMap::new();
    let mut declare = |name:String, is_type:bool, sig:Option<&Signature>, span:&Span| {
        // Layout owns duplicate type definitions. Share its namespace with all other definitions.
        if names.insert(name.clone(), is_type).is_some_and(|was_type| !was_type || !is_type) {
            let mut d = diagnostic("E_DUPLICATE_DEF", span, format!("duplicate definition of {name}"));
            d.details = json!({"name":name});
            diagnostics.push(d);
        }
        if let Some(h) = sig.and_then(|s| signature_hash(s, &types)) { signatures.insert(name, h); }
    };
    match &ast.kind {
        FileKind::Program(items) => for item in items {
            match &item.kind {
                ItemKind::Struct(s) => declare(s.name.clone(), true, None, &item.span),
                ItemKind::Enum(e) => declare(e.name.clone(), true, None, &item.span),
                ItemKind::Cell { name, .. } => declare(name.clone(), false, None, &item.span),
                ItemKind::Function(f) => declare(qname(&f.signature.name), false, Some(&f.signature), &item.span),
                ItemKind::Extern(e) => declare(qname(&e.signature.name), false, Some(&e.signature), &item.span),
                ItemKind::Main(_) | ItemKind::Import(_) => {}
            }
        },
        FileKind::Patch(patch) => for item in &patch.kind.items {
            match &item.kind {
                PatchItemKind::Struct(s) => declare(s.name.clone(), true, None, &item.span),
                PatchItemKind::Enum(e) => declare(e.name.clone(), true, None, &item.span),
                PatchItemKind::Function(f) => declare(qname(&f.signature.name), false, Some(&f.signature), &item.span),
                PatchItemKind::Extern(e) => declare(qname(&e.signature.name), false, Some(&e.signature), &item.span),
                _ => {}
            }
        },
    }
    diagnostics.sort_by_key(|d| d.span.start);
    let frames = frames(&ast);
    let expression_types = wire::slots(&ast);
    (ProgramIr { ast, types, signatures, expression_types, frames, drops: BTreeMap::new() }, diagnostics)
}

/// The layout of inferred bindings is known only after the checker fills their expression slots.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FrameSlot {
    Type(String), Borrow, Handle, Inferred(usize), OptionPayload(usize),
    /// The binder of `Name::V(x)`: the payload type of variant `V` of the scrutinee in this slot.
    VariantPayload(usize, String),
}

fn frames(ast: &Program) -> BTreeMap<String, Vec<FrameSlot>> {
    use walk::Event as E;
    let mut result = BTreeMap::new();
    let mut slots = Vec::new();
    let mut name = None;
    let mut expr_id = 0;
    walk::program(ast, &mut |event| match event {
        E::Function(sig) => {
            name = Some(qname(&sig.name));
            slots = sig.params.iter().map(|p| if matches!(p.mode, Mode::In | Mode::InOut) {
                FrameSlot::Borrow
            } else { FrameSlot::Type(type_name(&p.ty)) }).collect();
        }
        E::Main => {
            name = Some(crate::MAIN_BLOCK.to_string());
            slots = Vec::new();
        }
        E::EndFunction => if let Some(n) = name.take() { result.insert(n, std::mem::take(&mut slots)); },
        E::Expr(_) => expr_id += 1,
        E::Local(t) if name.is_some() => slots.push(t.map_or(FrameSlot::Inferred(expr_id), |t| FrameSlot::Type(type_name(t)))),
        E::Range if name.is_some() => slots.push(FrameSlot::Inferred(expr_id)),
        E::Handle if name.is_some() => slots.push(FrameSlot::Handle),
        E::Payload(n) if name.is_some() => slots.extend(std::iter::repeat_n(FrameSlot::OptionPayload(expr_id), n)),
        E::VariantBinder(v) if name.is_some() => slots.push(FrameSlot::VariantPayload(expr_id, v.into())),
        _ => {}
    });
    result
}

impl ProgramIr {
    /// Resolve calls in code submitted separately from this checked program.
    pub fn resolve_block_calls(&self, block: &mut Block) {
        zorn_syntax::resolve_block_module_calls(block, |prefix, name| {
            self.signatures.contains_key(name)
                && !self.types.get(prefix).is_some_and(|t| matches!(t.kind.as_str(), "enum" | "payload_enum"))
        });
    }

    /// Conservative source bound for parameters and local bindings; not the native stack certificate.
    pub fn frame_size(&self, name: &str) -> Option<u64> {
        let slots = self.frames.get(name)?;
        let inferred = |i| self.expression_types.get(i).and_then(Option::as_ref);
        let mut bytes = 0u64;
        let mut alignment = 1u64;
        for slot in slots {
            let (size, align) = match slot {
                FrameSlot::Borrow => (8, 8), FrameSlot::Handle => (8, 4),
                slot => {
                    let ty = match slot {
                        FrameSlot::Type(n) => self.types.get(n)?,
                        FrameSlot::Inferred(i) => self.types.get(inferred(*i)?)?,
                        FrameSlot::OptionPayload(i) => self.types.get(self.types.get(inferred(*i)?)?.elem.as_ref()?)?,
                        FrameSlot::VariantPayload(i, v) => {
                            let scrutinee = self.types.get(inferred(*i)?)?;
                            self.types.get(&scrutinee.fields.iter().find(|f| f.name == *v)?.ty)?
                        }
                        _ => unreachable!(),
                    };
                    (u64::from(ty.size), u64::from(ty.align))
                }
            };
            bytes = bytes.next_multiple_of(align) + size;
            alignment = alignment.max(align);
        }
        Some(bytes.next_multiple_of(alignment))
    }
}
