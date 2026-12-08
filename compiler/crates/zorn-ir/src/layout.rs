use std::collections::{BTreeMap, BTreeSet};

use zorn_syntax::*;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{diagnostic, hash, type_name};

pub type TypeTable = BTreeMap<String, TypeLayout>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TypeLayout {
    pub name: String,
    pub kind: String,
    pub size: u32,
    pub align: u32,
    pub copy: bool,
    pub type_hash: String,
    pub fields: Vec<FieldLayout>,
    pub variants: Vec<String>,
    pub elem: Option<String>,
    pub count: Option<u32>,
    pub payload_offset: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FieldLayout {
    pub name: String,
    pub ty: String,
    pub offset: u32,
}

impl TypeLayout {
    fn new(name: &str, kind: &str, size: u32, align: u32, copy: bool) -> Self {
        Self {
            name: name.into(), kind: kind.into(), size, align, copy,
            type_hash: String::new(), fields: Vec::new(), variants: Vec::new(),
            elem: None, count: None, payload_offset: None,
        }
    }
}

const SCALARS: &[(&str, u32)] = &[
    ("bool", 1), ("i8", 1), ("u8", 1), ("i16", 2), ("u16", 2),
    ("i32", 4), ("u32", 4), ("f32", 4), ("i64", 8), ("u64", 8),
    ("usize", 8), ("f64", 8),
];

// The non-storage markers `str` and `void` use the scalar hash but have no layout entry.
/// The canonical spelling of the owned byte buffer type (A62).
pub const BYTES: &str = "Bytes";
/// `zorn_bytes_t`: `{ uint8_t *data; uint32_t len; uint32_t cap; }` (ABI 1, A62).
pub const BYTES_SIZE: u32 = 16;
/// The largest number of bytes one buffer holds (A62): its length is a `u32`.
pub const BYTES_MAX: u64 = u32::MAX as u64;
/// The canonical spelling of owned UTF-8 text (A79); it has the representation of `Bytes`.
pub const STRING: &str = "String";

pub(crate) fn scalar_hash(name: &str) -> String {
    hash(&json!({"zorn": "type/v1", "kind": "primitive", "name": name}))
}

struct Edge<'a> {
    name: String,
    span: &'a Span,
}

enum Shape<'a> {
    Struct(Vec<(&'a str, Edge<'a>)>),
    Enum(&'a [Variant]),
    /// An enum with at least one payload variant (§10.6.3); payloads are value edges.
    PayloadEnum(Vec<(&'a str, Option<Edge<'a>>)>),
    Array(Edge<'a>, u32),
    Option(Edge<'a>),
    Handle(Edge<'a>),
    Arena(Edge<'a>),
    Seq(Edge<'a>),
    Bytes,
    String,
}

impl<'a> Shape<'a> {
    fn next_value_edge(&self, cursor: &mut usize) -> Option<&Edge<'a>> {
        if let Self::PayloadEnum(variants) = self {
            for (_, payload) in &variants[*cursor..] {
                *cursor += 1;
                if let Some(edge) = payload { return Some(edge); }
            }
            return None;
        }
        let index = *cursor;
        *cursor += 1;
        match self {
            Self::Struct(fields) => fields.get(index).map(|(_, ty)| ty),
            Self::Array(elem, _) | Self::Option(elem) | Self::Arena(elem) | Self::Seq(elem) if index == 0 => Some(elem),
            _ => None,
        }
    }

    fn compute(&self, name: &str, span: &Span, table: &TypeTable, out: &mut Vec<Diagnostic>) -> Option<TypeLayout> {
        let overflow = || diagnostic("E_TARGET_UNSUPPORTED", span, format!("Layout of {name} exceeds the ABI's 32-bit size limit"));
        let build = || -> Result<Option<TypeLayout>, Diagnostic> {
            let (mut layout, preimage): (TypeLayout, Value) = match self {
                Self::Struct(fields) => {
                    let mut layout = TypeLayout::new(name, "struct", 0, 1, true);
                    let mut preimage_fields = Vec::with_capacity(fields.len());
                    for (field, edge) in fields {
                        let Some(ty) = table.get(&edge.name) else { return Ok(None) };
                        let offset = align_up(layout.size, ty.align).ok_or_else(overflow)?;
                        layout.size = offset.checked_add(ty.size).ok_or_else(overflow)?;
                        layout.align = layout.align.max(ty.align);
                        layout.copy &= ty.copy;
                        layout.fields.push(FieldLayout { name: (*field).into(), ty: edge.name.clone(), offset });
                        preimage_fields.push(json!({"name": field, "type_hash": ty.type_hash, "offset": offset}));
                    }
                    layout.size = align_up(layout.size, layout.align).ok_or_else(overflow)?;
                    let preimage = json!({"zorn": "type/v1", "kind": "struct", "name": name,
                        "copy": layout.copy, "size": layout.size, "align": layout.align, "fields": preimage_fields});
                    (layout, preimage)
                }
                Self::Enum(variants) => {
                    let mut layout = TypeLayout::new(name, "enum", 4, 4, true);
                    layout.variants = variants.iter().map(|variant| variant.kind.name().to_string()).collect();
                    let preimage = json!({"zorn": "type/v1", "kind": "enum", "name": name, "variants": layout.variants});
                    (layout, preimage)
                }
                Self::Bytes | Self::String => {
                    let kind = if matches!(self, Self::Bytes) { "bytes" } else { "string" };
                    let layout = TypeLayout::new(name, kind, BYTES_SIZE, 8, false);
                    (layout, json!({"zorn": "type/v1", "kind": kind}))
                }
                Self::PayloadEnum(variants) => {
                    // Tag `u32` at 0; every payload starts at the common `payload_offset`.
                    let (mut align, mut size, mut copy) = (4, 0, true);
                    let mut payloads = Vec::with_capacity(variants.len());
                    for (_, edge) in variants {
                        let Some(edge) = edge else { payloads.push(None); continue };
                        let Some(ty) = table.get(&edge.name) else { return Ok(None) };
                        align = align.max(ty.align);
                        size = size.max(ty.size);
                        copy &= ty.copy;
                        payloads.push(Some((edge.name.clone(), ty)));
                    }
                    let payload_offset = align_up(4, align).ok_or_else(overflow)?;
                    let total = payload_offset.checked_add(size).and_then(|end| align_up(end, align)).ok_or_else(overflow)?;
                    let mut layout = TypeLayout::new(name, "payload_enum", total, align, copy);
                    layout.payload_offset = Some(payload_offset);
                    let mut preimage_variants = Vec::with_capacity(variants.len());
                    for ((variant, _), payload) in variants.iter().zip(&payloads) {
                        layout.variants.push((*variant).into());
                        if let Some((ty_name, _)) = payload {
                            layout.fields.push(FieldLayout { name: (*variant).into(), ty: ty_name.clone(), offset: payload_offset });
                        }
                        preimage_variants.push(json!({"name": variant, "payload": payload.as_ref().map(|(_, ty)| &ty.type_hash)}));
                    }
                    let preimage = json!({"zorn": "type/v1", "kind": "payload_enum", "name": name, "copy": copy,
                        "size": total, "align": align, "payload_offset": payload_offset, "variants": preimage_variants});
                    (layout, preimage)
                }
                Self::Handle(elem) => {
                    let mut layout = TypeLayout::new(name, "handle", 8, 4, true);
                    layout.elem = Some(elem.name.clone());
                    (layout, json!({"zorn": "type/v1", "kind": "handle", "elem": elem.name}))
                }
                Self::Array(elem, _) | Self::Option(elem) | Self::Arena(elem) | Self::Seq(elem) => {
                    let Some(ty) = table.get(&elem.name) else { return Ok(None) };
                    let mut layout = match self {
                        Self::Array(_, count) => {
                            let size = ty.size.checked_mul(*count).ok_or_else(overflow)?;
                            let mut layout = TypeLayout::new(name, "array", size, ty.align, ty.copy);
                            layout.count = Some(*count);
                            layout
                        }
                        Self::Option(_) if ty.copy => {
                            let size = ty.align.checked_add(ty.size).ok_or_else(overflow)?;
                            let mut layout = TypeLayout::new(name, "option", size, ty.align, true);
                            layout.payload_offset = Some(ty.align);
                            layout
                        }
                        Self::Arena(_) if ty.copy => {
                            align_up(ty.size.max(4), ty.align.max(4)).ok_or_else(overflow)?;
                            TypeLayout::new(name, "arena", 40, 8, false)
                        }
                        Self::Seq(_) => TypeLayout::new(name, "seq", BYTES_SIZE, 8, false),
                        Self::Option(_) => return Err(diagnostic("E_OPTION_ELEM_NOT_COPY", elem.span, "Option elements must be Copy")),
                        Self::Arena(_) => return Err(diagnostic("E_ARENA_ELEM_NOT_COPY", elem.span, "Arena elements must be Copy")),
                        _ => unreachable!(),
                    };
                    layout.elem = Some(elem.name.clone());
                    let mut preimage = json!({"zorn": "type/v1", "kind": layout.kind, "elem": ty.type_hash});
                    if let Some(count) = layout.count {
                        preimage["count"] = json!(count);
                    }
                    (layout, preimage)
                }
            };
            layout.type_hash = hash(&preimage);
            Ok(Some(layout))
        };
        match build() {
            Ok(layout) => layout,
            Err(error) => { out.push(error); None }
        }
    }
}

/// Why the length of an array type or repeat expression is not admitted (§4.5, §4.7).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArrayCountError {
    /// A suffixed length has no value of its suffix type (`E_LITERAL_RANGE`).
    Range(Primitive),
    /// The length is zero (`E_ARRAY_LEN_ZERO`).
    Zero,
    /// The length exceeds the ABI's 32-bit limit (`E_TARGET_UNSUPPORTED`).
    Limit,
}

impl ArrayCountError {
    pub fn code(self) -> &'static str {
        match self {
            Self::Range(_) => "E_LITERAL_RANGE",
            Self::Zero => "E_ARRAY_LEN_ZERO",
            Self::Limit => "E_TARGET_UNSUPPORTED",
        }
    }

    pub fn message(self) -> String {
        match self {
            Self::Range(p) => format!("The literal does not fit {}", p.spelling()),
            Self::Zero => "Arrays must have at least one element".into(),
            Self::Limit => "Array length exceeds the ABI's 32-bit limit".into(),
        }
    }

    pub fn details(self, literal: &IntegerLiteral) -> Value {
        match self {
            Self::Range(p) => json!({"type": p.spelling(), "digits": literal.digits}),
            Self::Zero | Self::Limit => json!({"length": literal.digits}),
        }
    }
}

/// The element count written as an array length. Like any typed literal, a suffixed length must fit its
/// suffix type before it counts (§4.7); every length is then between 1 and the ABI's 32-bit limit.
pub fn array_count(literal: &IntegerLiteral) -> Result<u32, ArrayCountError> {
    use Primitive::*;
    let radix = match literal.radix { Radix::Decimal => 10, Radix::Hex => 16, Radix::Binary => 2 };
    if let Some(p) = literal.suffix {
        let max = match p {
            I8 => i8::MAX.unsigned_abs().into(),
            I16 => i16::MAX.unsigned_abs().into(),
            I32 => i32::MAX.unsigned_abs().into(),
            I64 => i64::MAX.unsigned_abs(),
            U8 => u8::MAX.into(),
            U16 => u16::MAX.into(),
            U32 => u32::MAX.into(),
            U64 | Usize => u64::MAX,
            Bool | F32 | F64 => return Err(ArrayCountError::Range(p)),
        };
        if !u64::from_str_radix(&literal.digits, radix).is_ok_and(|value| value <= max) {
            return Err(ArrayCountError::Range(p));
        }
    }
    match u32::from_str_radix(&literal.digits, radix) {
        Ok(0) => Err(ArrayCountError::Zero),
        Ok(count) => Ok(count),
        Err(_) => Err(ArrayCountError::Limit),
    }
}

fn align_up(size: u32, align: u32) -> Option<u32> {
    size.checked_add((0u32.wrapping_sub(size)) & (align - 1))
}

#[derive(Default)]
struct Graph<'a> {
    nodes: BTreeMap<String, (Shape<'a>, &'a Span)>,
    declared: BTreeSet<&'a str>,
    diagnostics: Vec<Diagnostic>,
    patch: bool,
}

impl<'a> Graph<'a> {
    fn resolve(&mut self, name: &str, span: &Span) {
        if !self.patch && !self.declared.contains(name) && !SCALARS.iter().any(|(scalar, _)| *scalar == name) {
            self.report("E_UNKNOWN_TYPE", span, format!("Unknown type {name}"));
        }
    }

    fn report(&mut self, code: &'static str, span: &Span, message: impl Into<String>) {
        self.diagnostics.push(diagnostic(code, span, message));
    }

    fn count(&mut self, literal: &IntegerLiteral, span: &Span) -> Option<u32> {
        array_count(literal).map_err(|error| {
            let mut diagnostic = diagnostic(error.code(), span, error.message());
            diagnostic.details = error.details(literal);
            self.diagnostics.push(diagnostic);
        }).ok()
    }

    fn ty(&mut self, ty: &'a Type) -> Option<Edge<'a>> {
        let shape = match &ty.kind {
            TypeKind::Primitive(_) => None,
            TypeKind::Named(named) => { self.resolve(&named.name, &ty.span); None }
            TypeKind::Str => {
                self.report("E_STR_NOT_STORABLE", &ty.span, "str is only allowed as an in parameter of a platform import");
                return None;
            }
            TypeKind::Array(elem, count) => {
                let elem = self.ty(elem);
                let count = self.count(count, ty.diagnostic_span());
                Some(Shape::Array(elem?, count?))
            }
            TypeKind::Option(elem) => Some(Shape::Option(self.ty(elem)?)),
            TypeKind::Handle(elem) => Some(Shape::Handle(self.ty(elem)?)),
            TypeKind::Arena(elem) => Some(Shape::Arena(self.ty(elem)?)),
            TypeKind::Seq(elem) => Some(Shape::Seq(self.ty(elem)?)),
            TypeKind::Bytes => Some(Shape::Bytes),
            TypeKind::String => Some(Shape::String),
        };
        let name = type_name(ty);
        if let Some(shape) = shape {
            self.nodes.entry(name.clone()).or_insert((shape, &ty.span));
        }
        Some(Edge { name, span: &ty.span })
    }

    fn structure(&mut self, decl: &'a StructDecl, span: &'a Span) {
        if decl.fields.is_empty() {
            self.report("E_EMPTY_STRUCT", span, "Structs must have at least one field");
            return;
        }
        let mut seen = BTreeSet::new();
        let mut fields = Vec::with_capacity(decl.fields.len());
        let mut valid = true;
        for field in &decl.fields {
            let (name, ty) = &field.kind;
            if !seen.insert(name) {
                self.report("E_DUPLICATE_FIELD", &field.span, format!("Duplicate field {name} in {}", decl.name));
                valid = false;
            }
            if let Some(edge) = self.ty(ty) { fields.push((name.as_str(), edge)); } else { valid = false; }
        }
        if valid {
            self.nodes.entry(decl.name.clone()).or_insert((Shape::Struct(fields), span));
        }
    }

    fn enumeration(&mut self, decl: &'a EnumDecl, span: &'a Span) {
        let mut seen = BTreeSet::new();
        let mut valid = true;
        let mut payloads = Vec::with_capacity(decl.variants.len());
        for variant in &decl.variants {
            let name = variant.kind.name();
            if !seen.insert(name) {
                self.report("E_DUPLICATE_DEF", &variant.span, format!("Duplicate variant {name} in {}", decl.name));
                valid = false;
            }
            match variant.kind.payload() {
                None => payloads.push((name, None)),
                Some(ty) => match self.ty(ty) {
                    Some(edge) => payloads.push((name, Some(edge))),
                    None => valid = false,
                },
            }
        }
        if valid {
            let shape = if payloads.iter().any(|(_, edge)| edge.is_some()) { Shape::PayloadEnum(payloads) } else { Shape::Enum(&decl.variants) };
            self.nodes.entry(decl.name.clone()).or_insert((shape, span));
        }
    }

    fn signature(&mut self, signature: &'a Signature, external: bool) {
        for param in &signature.params {
            if !(external && param.mode == Mode::In && matches!(param.ty.kind, TypeKind::Str)) {
                self.ty(&param.ty);
            }
        }
        if let Some(ret) = &signature.ret { self.ty(ret); }
    }
}

fn solve(nodes: &BTreeMap<String, (Shape<'_>, &Span)>, roots: &[&str], table: &mut TypeTable, out: &mut Vec<Diagnostic>) {
    // Declaration chains are not bounded by the parser's nesting limit.
    let mut done = BTreeSet::new();
    let mut active = BTreeSet::new();
    let mut pending = Vec::new();
    for name in roots.iter().copied().chain(nodes.keys().map(String::as_str)) {
        if done.contains(name) || table.contains_key(name) || !nodes.contains_key(name) { continue; }
        pending.push((name, 0));
        active.insert(name);
        while let Some((name, next)) = pending.last_mut() {
            let (shape, span) = &nodes[*name];
            if let Some(edge) = shape.next_value_edge(next) {
                let dep = edge.name.as_str();
                if active.contains(dep) {
                    out.push(diagnostic("E_LAYOUT_CYCLE", edge.span, format!("Layout of {dep} depends on itself by value")));
                } else if !done.contains(dep) && !table.contains_key(dep) && nodes.contains_key(dep) {
                    active.insert(dep);
                    pending.push((dep, 0));
                }
            } else {
                if let Some(layout) = shape.compute(name, span, table, out) {
                    table.insert((*name).into(), layout);
                }
                active.remove(*name);
                done.insert(*name);
                pending.pop();
            }
        }
    }

    // Handle edges do not participate in layout/hash ordering, but their targets must exist.
    let mut dependents: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    let mut invalid = Vec::new();
    for (name, (shape, _)) in nodes {
        if !table.contains_key(name) { continue; }
        if let Shape::Handle(elem) = shape {
            dependents.entry(&elem.name).or_default().push(name);
            if !table.contains_key(&elem.name) { invalid.push(name.as_str()); }
        } else {
            let mut cursor = 0;
            while let Some(edge) = shape.next_value_edge(&mut cursor) {
                dependents.entry(&edge.name).or_default().push(name);
            }
        }
    }
    while let Some(name) = invalid.pop() {
        if table.remove(name).is_some() {
            if let Some(users) = dependents.remove(name) { invalid.extend(users); }
        }
    }
}

/// Resolve all declared storage types for the compiler's LP64 little-endian ABI.
/// Standalone patches defer resolution of inherited names until merged with their base.
pub fn layouts(ast: &Program, diagnostics: &mut Vec<Diagnostic>) -> TypeTable {
    layouts_for_target(ast, diagnostics, cfg!(all(target_pointer_width = "64", target_endian = "little", not(target_os = "windows"))))
}

fn layouts_for_target(ast: &Program, diagnostics: &mut Vec<Diagnostic>, little_endian_lp64: bool) -> TypeTable {
    let mut graph = Graph { patch: matches!(&ast.kind, FileKind::Patch(_)), ..Graph::default() };
    let mut declarations = Vec::new();
    let mut duplicates = BTreeSet::new();
    let mut declare = |name, span: &Span| {
        if graph.declared.insert(name) {
            declarations.push(name);
        } else {
            duplicates.insert(name);
            graph.report("E_DUPLICATE_DEF", span, format!("Duplicate type {name}"));
        }
    };
    match &ast.kind {
        FileKind::Program(items) => for item in items {
            match &item.kind {
                ItemKind::Struct(decl) => declare(decl.name.as_str(), item.diagnostic_span()),
                ItemKind::Enum(decl) => declare(decl.name.as_str(), item.diagnostic_span()),
                _ => {}
            }
        },
        FileKind::Patch(patch) => for item in &patch.kind.items {
            match &item.kind {
                PatchItemKind::Struct(decl) => declare(decl.name.as_str(), item.diagnostic_span()),
                PatchItemKind::Enum(decl) => declare(decl.name.as_str(), item.diagnostic_span()),
                _ => {}
            }
        },
    }
    match &ast.kind {
        FileKind::Program(items) => for item in items {
            match &item.kind {
                ItemKind::Struct(decl) => graph.structure(decl, item.diagnostic_span()),
                ItemKind::Enum(decl) => graph.enumeration(decl, item.diagnostic_span()),
                ItemKind::Function(function) => graph.signature(&function.signature, false),
                ItemKind::Extern(external) => graph.signature(&external.signature, true),
                ItemKind::Cell { members, .. } => for member in members {
                    if let CellMemberKind::State(name) = &member.kind { graph.resolve(name, &member.span); }
                },
                ItemKind::Main(_) | ItemKind::Import(_) => {}
            }
        },
        FileKind::Patch(patch) => for item in &patch.kind.items {
            match &item.kind {
                PatchItemKind::Struct(decl) => graph.structure(decl, item.diagnostic_span()),
                PatchItemKind::Enum(decl) => graph.enumeration(decl, item.diagnostic_span()),
                PatchItemKind::Function(function) => graph.signature(&function.signature, false),
                PatchItemKind::Extern(external) => graph.signature(&external.signature, true),
                PatchItemKind::Member(_) | PatchItemKind::Migrate { .. } | PatchItemKind::Remove(_) => {}
            }
        },
    }
    use crate::walk::Event;
    crate::walk::program(ast, &mut |event| match event {
        Event::Type(ty) => { graph.ty(ty); }
        Event::Old(n, span) => graph.resolve(&n.name, span),
        Event::Expr(e) => match &e.kind {
            ExprKind::Struct { name, .. } => graph.resolve(name, &e.span),
            ExprKind::Repeat(_, count) => { graph.count(count, e.diagnostic_span()); }
            _ => {}
        },
        _ => {}
    });
    for name in duplicates { graph.nodes.remove(name); }
    if !little_endian_lp64 {
        graph.report("E_TARGET_UNSUPPORTED", &ast.span, "Only little-endian LP64 targets are supported");
    }
    let mut table = SCALARS.iter().map(|&(name, size)| {
        let mut layout = TypeLayout::new(name, "primitive", size, size, true);
        layout.type_hash = scalar_hash(name);
        (name.into(), layout)
    }).collect();
    solve(&graph.nodes, &declarations, &mut table, &mut graph.diagnostics);
    graph.diagnostics.sort_by_key(|diag| diag.span.start);
    diagnostics.extend(graph.diagnostics);
    table
}

/// Intern a concrete storage type (including any nested composites) against an existing table.
pub fn intern_type(types: &mut TypeTable, ty: &Type) -> Result<(), String> {
    let name = type_name(ty);
    if types.contains_key(&name) { return Ok(()); }
    let mut graph = Graph { patch: true, ..Graph::default() };
    graph.ty(ty);
    let Graph { nodes, mut diagnostics, .. } = graph;
    solve(&nodes, &[], types, &mut diagnostics);
    if let Some(error) = diagnostics.into_iter().next() {
        Err(format!("{}: {}", error.code, error.message))
    } else if !types.contains_key(&name) {
        Err(format!("Cannot lay out {name}"))
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unsupported_target_profile_is_reported() {
        let (ast, mut diagnostics) = parse_program("struct S { value: u8 }", "layout.zorn");
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
        layouts_for_target(&ast.unwrap(), &mut diagnostics, false);
        assert_eq!(diagnostics.iter().map(|d| d.code).collect::<Vec<_>>(), ["E_TARGET_UNSUPPORTED"]);
    }
}
