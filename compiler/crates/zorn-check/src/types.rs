//! Checker-side types and the declarations of a program they refer to.
use std::collections::BTreeMap;

use zorn_ir::{ArrayCountError, ProgramIr, TypeTable, array_count, intern_type, qname};
use zorn_syntax::{
    FileKind, IntegerLiteral, ItemKind, Mode, NamedType, Node, Primitive, Radix, Signature, Span, Type, TypeKind,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Ty {
    Prim(Primitive),
    /// A struct or enum. `old` holds the full type hash of a type of the base program in a migration.
    Named { name: String, old: Option<String> },
    Array(Box<Ty>, u32),
    Arena(Box<Ty>),
    Seq(Box<Ty>),
    Handle(Box<Ty>),
    Option(Box<Ty>),
    /// The owned growable byte buffer (A62).
    Bytes,
    /// Owned, always well-formed UTF-8 text (A79).
    String,
    Str,
    Void,
    /// Poison: an error was already reported, so nothing derived from it is reported again.
    Error,
}

use Primitive as P;

impl Ty {
    pub(crate) const BOOL: Ty = Ty::Prim(P::Bool);
    pub(crate) const USIZE: Ty = Ty::Prim(P::Usize);
    pub(crate) const U32: Ty = Ty::Prim(P::U32);

    pub(crate) fn named(name: &str) -> Ty { Ty::Named { name: name.into(), old: None } }

    /// The canonical spelling used in expression type slots; base-program types carry their hash.
    pub(crate) fn spelling(&self) -> String { self.render(true) }

    /// The spelling inside the program that declares the type.
    pub(crate) fn own_spelling(&self) -> String { self.render(false) }

    fn render(&self, hashes: bool) -> String {
        match self {
            Ty::Prim(p) => p.spelling().into(),
            Ty::Named { name, old: Some(hash) } if hashes => format!("{name}#{hash}"),
            Ty::Named { name, .. } => name.clone(),
            Ty::Array(t, n) => format!("[{}; {n}]", t.render(hashes)),
            Ty::Arena(t) => format!("Arena<{}>", t.render(hashes)),
            Ty::Seq(t) => format!("Seq<{}>", t.render(hashes)),
            Ty::Handle(t) => format!("Handle<{}>", t.render(hashes)),
            Ty::Option(t) => format!("Option<{}>", t.render(hashes)),
            Ty::Bytes => zorn_ir::BYTES.into(),
            Ty::String => zorn_ir::STRING.into(),
            Ty::Str => "str".into(),
            Ty::Void => "void".into(),
            Ty::Error => "{error}".into(),
        }
    }

    pub(crate) fn is_error(&self) -> bool {
        match self {
            Ty::Error => true,
            Ty::Array(t, _) | Ty::Arena(t) | Ty::Seq(t) | Ty::Handle(t) | Ty::Option(t) => t.is_error(),
            _ => false,
        }
    }

    pub(crate) fn mentions_old(&self) -> bool {
        match self {
            Ty::Named { old, .. } => old.is_some(),
            Ty::Array(t, _) | Ty::Arena(t) | Ty::Seq(t) | Ty::Handle(t) | Ty::Option(t) => t.mentions_old(),
            _ => false,
        }
    }

    pub(crate) fn element(&self) -> Option<&Ty> {
        match self {
            Ty::Array(t, _) | Ty::Arena(t) | Ty::Seq(t) | Ty::Handle(t) | Ty::Option(t) => Some(t),
            _ => None,
        }
    }

    pub(crate) fn prim(&self) -> Option<Primitive> { if let Ty::Prim(p) = self { Some(*p) } else { None } }
    pub(crate) fn is_int(&self) -> bool { self.prim().is_some_and(is_int) }
    pub(crate) fn is_float(&self) -> bool { matches!(self, Ty::Prim(P::F32 | P::F64)) }
    pub(crate) fn is_numeric(&self) -> bool { self.is_int() || self.is_float() }
}

pub(crate) fn is_int(p: Primitive) -> bool { !matches!(p, P::Bool | P::F32 | P::F64) }
pub(crate) fn is_signed(p: Primitive) -> bool { matches!(p, P::I8 | P::I16 | P::I32 | P::I64 | P::F32 | P::F64) }

/// A user function or platform import as seen by a caller.
#[derive(Debug, Clone)]
pub(crate) struct Callee {
    pub params: Vec<(Mode, Ty)>,
    pub ret: Ty,
}

/// The declarations of one program. Types without a valid layout resolve to poison.
pub(crate) struct Model {
    pub structs: BTreeMap<String, Vec<(String, Ty)>>,
    pub enums: BTreeMap<String, Vec<String>>,
    /// The payload types of the payload variants of each payload enum (§10.6.3).
    pub payloads: BTreeMap<String, BTreeMap<String, Ty>>,
    pub functions: BTreeMap<String, Callee>,
    pub state: Option<Ty>,
    pub types: TypeTable,
    /// Set for the base program of a migration: its named types carry their hashes.
    old: bool,
}

impl Model {
    pub(crate) fn new(ir: &ProgramIr, old: bool) -> Self {
        let mut model = Model { structs: BTreeMap::new(), enums: BTreeMap::new(), payloads: BTreeMap::new(), functions: BTreeMap::new(),
            state: None, types: ir.types.clone(), old };
        let FileKind::Program(items) = &ir.ast.kind else { return model };
        for item in items {
            match &item.kind {
                ItemKind::Enum(e) if matches!(model.kind(&e.name), Some("enum" | "payload_enum")) => {
                    model.enums.entry(e.name.clone()).or_insert_with(|| e.variants.iter().map(|v| v.kind.name().to_string()).collect());
                }
                _ => {}
            }
        }
        for item in items {
            match &item.kind {
                ItemKind::Struct(s) if model.kind(&s.name) == Some("struct") && !model.structs.contains_key(&s.name) => {
                    let fields = s.fields.iter().map(|f| (f.kind.0.clone(), model.resolve(&f.kind.1))).collect();
                    model.structs.insert(s.name.clone(), fields);
                }
                ItemKind::Enum(e) if model.kind(&e.name) == Some("payload_enum") && !model.payloads.contains_key(&e.name) => {
                    let payloads = e.variants.iter().filter_map(|v| Some((v.kind.name().to_string(), model.resolve(v.kind.payload()?)))).collect();
                    model.payloads.insert(e.name.clone(), payloads);
                }
                ItemKind::Function(f) => model.declare(&f.signature),
                ItemKind::Extern(e) => model.declare(&e.signature),
                ItemKind::Cell { members, .. } if model.state.is_none() => {
                    model.state = members.iter().find_map(|m| match &m.kind {
                        zorn_syntax::CellMemberKind::State(name) => Some(model.named(name)),
                        _ => None,
                    });
                }
                _ => {}
            }
        }
        model
    }

    fn kind(&self, name: &str) -> Option<&str> { self.types.get(name).map(|t| t.kind.as_str()) }

    fn declare(&mut self, sig: &Signature) {
        let name = qname(&sig.name);
        if self.functions.contains_key(&name) { return; }
        let params = sig.params.iter().map(|p| {
            let ty = if matches!(p.ty.kind, TypeKind::Str) && p.mode == Mode::In { Ty::Str } else { self.resolve(&p.ty) };
            (p.mode, ty)
        }).collect();
        let ret = sig.ret.as_ref().map_or(Ty::Void, |t| self.resolve(t));
        self.functions.insert(name, Callee { params, ret });
    }

    /// A struct or enum of this program by name, or poison.
    pub(crate) fn named(&self, name: &str) -> Ty {
        if self.structs.contains_key(name) || self.enums.contains_key(name) || matches!(self.kind(name), Some("struct" | "enum" | "payload_enum")) {
            let old = self.old.then(|| self.types[name].type_hash.clone());
            Ty::Named { name: name.into(), old }
        } else {
            Ty::Error
        }
    }

    /// Resolve a declared type silently: invalid declarations were reported when the IR was lowered.
    pub(crate) fn resolve(&self, ty: &Type) -> Ty {
        let resolved = match &ty.kind {
            TypeKind::Primitive(p) => return Ty::Prim(*p),
            TypeKind::Str => return Ty::Error,
            TypeKind::Named(NamedType { name, hash: None }) => return self.named(name),
            TypeKind::Named(_) => return Ty::Error,
            TypeKind::Array(t, n) => match array_len(n) {
                Ok(n) => Ty::Array(Box::new(self.resolve(t)), n),
                Err(_) => Ty::Error,
            },
            TypeKind::Arena(t) => Ty::Arena(Box::new(self.resolve(t))),
            TypeKind::Seq(t) => Ty::Seq(Box::new(self.resolve(t))),
            TypeKind::Handle(t) => Ty::Handle(Box::new(self.resolve(t))),
            TypeKind::Option(t) => Ty::Option(Box::new(self.resolve(t))),
            TypeKind::Bytes => Ty::Bytes,
            TypeKind::String => Ty::String,
        };
        self.valid(resolved)
    }

    /// Poison a composite type that has no layout (an invalid element, for example).
    pub(crate) fn valid(&self, ty: Ty) -> Ty {
        if ty.is_error() || self.types.contains_key(&ty.own_spelling()) { ty } else { Ty::Error }
    }

    pub(crate) fn is_copy(&self, ty: &Ty) -> bool {
        match ty {
            Ty::Arena(_) | Ty::Seq(_) | Ty::Bytes | Ty::String => false,
            Ty::Array(t, _) | Ty::Option(t) => self.is_copy(t),
            Ty::Named { name, .. } => self.types.get(name).is_none_or(|t| t.copy),
            _ => true,
        }
    }

    /// A C-like or payload enum: a `match` scrutinee.
    pub(crate) fn is_enum(&self, ty: &Ty) -> bool {
        matches!(ty, Ty::Named { name, .. } if self.enums.contains_key(name))
    }

    /// An enum with at least one payload variant (§10.6.3).
    pub(crate) fn is_payload_enum(&self, ty: &Ty) -> bool {
        matches!(ty, Ty::Named { name, .. } if self.payloads.contains_key(name))
    }

    /// A C-like enum: comparable with `==` and convertible to and from `u32`.
    pub(crate) fn is_c_enum(&self, ty: &Ty) -> bool { self.is_enum(ty) && !self.is_payload_enum(ty) }

    /// The declared payload type of a variant of an enum, `None` for a unit variant.
    pub(crate) fn payload(&self, name: &str, variant: &str) -> Option<&Ty> { self.payloads.get(name)?.get(variant) }

}

/// The length of an array type or repeat expression; the error says which diagnostic rejects it.
pub(crate) fn array_len(n: &IntegerLiteral) -> Result<u32, ArrayCountError> {
    array_count(n)
}

pub(crate) fn dummy_span() -> Span {
    Span { file: Default::default(), start: 0, end: 0, line: 1, col: 1, end_line: 1, end_col: 1 }
}

fn node<T>(kind: T) -> Node<T> {
    Node { kind, span: dummy_span(), focus: None, cap_locations: None, parts: None, trivia: Default::default() }
}

/// The syntax of a type of the checked program, for interning inferred composites.
pub(crate) fn ast_type(ty: &Ty) -> Option<Type> {
    let wrap = |t: &Ty| ast_type(t).map(Box::new);
    let kind = match ty {
        Ty::Prim(p) => TypeKind::Primitive(*p),
        Ty::Named { name, .. } => TypeKind::Named(NamedType { name: name.clone(), hash: None }),
        Ty::Array(t, n) => TypeKind::Array(wrap(t)?, IntegerLiteral { digits: n.to_string(), radix: Radix::Decimal, suffix: None }),
        Ty::Arena(t) => TypeKind::Arena(wrap(t)?),
        Ty::Seq(t) => TypeKind::Seq(wrap(t)?),
        Ty::Handle(t) => TypeKind::Handle(wrap(t)?),
        Ty::Option(t) => TypeKind::Option(wrap(t)?),
        Ty::Bytes => TypeKind::Bytes,
        Ty::String => TypeKind::String,
        _ => return None,
    };
    Some(node(kind))
}

/// Add an inferred composite to the table; false if it has no layout.
pub(crate) fn intern(types: &mut TypeTable, ty: &Ty) -> bool {
    match ty {
        Ty::Str | Ty::Void => true,
        Ty::Error => false,
        _ => types.contains_key(&ty.spelling()) || ast_type(ty).is_some_and(|t| intern_type(types, &t).is_ok()),
    }
}

/// Parse a canonical type spelling of the checked program.
pub(crate) fn parse_type(spelling: &str) -> Option<Type> {
    zorn_syntax::parse_type(spelling, "type").0
}

