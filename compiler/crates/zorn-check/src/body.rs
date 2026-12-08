//! Elaboration of one function body or expression: types (§4.7, §4.8), ownership (§5.2),
//! borrows and mutability (§5.3) and the source frame bound (§5.1), in one structured walk.
use std::collections::{BTreeSet, HashMap, HashSet};

use zorn_ir::{DropPlan, TypeLayout, TypeTable, intern_type, qname};
use zorn_syntax::{
    Arg, AssignOp, BinaryOp, Block, Diagnostic, Else, Expr, ExprKind, FloatLiteral, ForIter, IntegerLiteral, Mode,
    NamedType, Pattern, Primitive, QName, Span, Stmt, StmtKind, Type, TypeKind, UnaryOp,
    diag::{Fix, Severity},
    fmt_expr,
};
use serde_json::{Value, json};

use crate::{
    borrow::{Path, Step, overlap},
    consts, error,
    own::{Life, join},
    types::{Model, Ty, array_len, ast_type, intern, is_int, is_signed, parse_type},
};

pub(crate) const FRAME_LIMIT: u64 = 64 * 1024;

pub(crate) const BUILTINS: &[&str] = &[
    "arena_new", "arena_alloc", "arena_free", "arena_contains", "arena_get", "arena_len", "is_some", "is_none",
    "unwrap", "unwrap_or", "wrapping_add", "wrapping_sub", "wrapping_mul", "swap", "println",
    "bytes_new", "bytes_push", "bytes_len", "bytes_get", "bytes_set", "bytes_clear",
    "seq_new", "seq_push", "seq_len", "seq_get", "seq_remove",
    "arg_count", "arg", "exit",
    "string_new", "string_from", "string_len", "string_char_count", "string_byte", "string_char_at", "string_next",
    "string_push_str", "string_append", "string_push_char", "string_slice", "string_find", "string_eq", "string_cmp",
    "string_clear", "string_push_utf8", "string_push_utf8_lossy", "string_to_bytes",
];

fn builtin_modes(name: &str) -> &'static [Mode] {
    use Mode::*;
    match name {
        "arena_new" | "seq_new" => &[],
        "arena_alloc" | "arena_free" | "seq_push" | "seq_remove" => &[InOut, Value],
        "arena_contains" | "arena_get" | "seq_get" => &[In, Value],
        "arena_len" | "bytes_len" | "seq_len" => &[In],
        "bytes_new" | "arg_count" => &[],
        "arg" | "exit" => &[Value],
        "bytes_push" => &[InOut, Value],
        "bytes_get" => &[In, Value],
        "bytes_set" => &[InOut, Value, Value],
        "bytes_clear" | "string_clear" => &[InOut],
        "string_new" => &[],
        "string_from" => &[Value],
        "string_len" | "string_char_count" | "string_to_bytes" => &[In],
        "string_byte" | "string_char_at" | "string_next" => &[In, Value],
        "string_push_str" | "string_push_char" => &[InOut, Value],
        "string_append" | "string_push_utf8" | "string_push_utf8_lossy" => &[InOut, In],
        "string_slice" => &[In, Value, Value],
        "string_find" => &[In, In, Value],
        "string_eq" | "string_cmp" => &[In, In],
        "is_some" | "is_none" | "unwrap" | "println" => &[Value],
        "swap" => &[InOut, InOut],
        _ => &[Value, Value],
    }
}

/// The base program of a migration and the conversions the patch verifier can derive.
pub(crate) struct OldCtx<'a> {
    pub model: Model,
    pub converts: &'a dyn Fn(&str, &str) -> bool,
}

/// A checked conversion use: expression preorder slot, optional spread field, and endpoints.
pub(crate) type Conversion<'a> = dyn Fn(usize, Option<&str>, &Ty, &Ty) -> Result<(), Value> + 'a;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Param(Mode),
    Let,
    Loop,
    Pattern,
    /// A binding supplied by the caller (`state`, `old`).
    Extra,
}

struct Binding {
    name: String,
    ty: Ty,
    kind: Kind,
    mutable: bool,
    span: Span,
    loop_depth: usize,
    used: bool,
}

#[derive(Clone, Copy)]
struct Ctx {
    /// The value is constructed directly in its destination and needs no temporary.
    in_place: bool,
    /// The value is stored or transferred, so an owned place must be moved.
    consume: bool,
}

const STORE: Ctx = Ctx { in_place: true, consume: true };
const OPERAND: Ctx = Ctx { in_place: false, consume: false };

#[derive(Clone, Copy, PartialEq, Eq)]
enum Access {
    Read,
    /// An `in`/`inout` argument, resolved after the whole argument list (§4.7).
    Deferred,
    Write,
}

struct Place {
    ty: Ty,
    path: Option<Path>,
}

/// An `inout` borrow taken by a call, visible to the calls that enclose it.
struct Inout<'a> {
    path: Path,
    marker: Span,
    call: &'a Expr,
    hoist: Option<&'a Stmt>,
}

pub(crate) struct Body<'a> {
    model: &'a Model,
    old: Option<&'a OldCtx<'a>>,
    types: &'a mut TypeTable,
    slot_of: &'a HashMap<usize, usize>,
    slots: &'a mut [Option<String>],
    pub(crate) conversion: Option<&'a Conversion<'a>>,
    pub diags: Vec<Diagnostic>,
    pub drops: DropPlan,
    warnings: bool,
    bindings: Vec<Binding>,
    scopes: Vec<Vec<usize>>,
    /// Index of the scope of each enclosing loop body.
    loops: Vec<usize>,
    life: Vec<Life>,
    reachable: bool,
    ret: Ty,
    frame: Vec<(u64, u64)>,
    inouts: Vec<Inout<'a>>,
    moves: Vec<(usize, Span)>,
    reported: HashSet<usize>,
    /// The statement before which a nested call can be hoisted into a `let`.
    hoist: Option<&'a Stmt>,
    /// Depth of right operands of `&&` and `||`, which are evaluated conditionally.
    conditional: usize,
    loop_poison: Vec<usize>,
    in_str: bool,
    /// Checking a standalone unit: types written in it were not validated by `zorn_ir::lower`.
    pub unit: bool,
    /// Checking the main block, the only body that may call `exit` (§10.6.5).
    pub main: bool,
    names: BTreeSet<String>,
    /// When recording, the inferred types this body interned, which a certificate must restore.
    pub interned: Option<BTreeSet<String>>,
}

pub(crate) struct Extra {
    pub name: String,
    pub ty: Ty,
    pub mutable: bool,
}

impl<'a> Body<'a> {
    pub(crate) fn new(model: &'a Model, old: Option<&'a OldCtx<'a>>, types: &'a mut TypeTable,
        slot_of: &'a HashMap<usize, usize>, slots: &'a mut [Option<String>], warnings: bool) -> Self
    {
        Body { model, old, types, slot_of, slots, conversion: None, diags: Vec::new(), drops: DropPlan::default(), warnings,
            bindings: Vec::new(), scopes: Vec::new(), loops: Vec::new(), life: Vec::new(), reachable: true,
            ret: Ty::Void, frame: Vec::new(), inouts: Vec::new(), moves: Vec::new(), reported: HashSet::new(),
            hoist: None, conditional: 0, loop_poison: Vec::new(), in_str: false, names: BTreeSet::new(), unit: false, main: false, interned: None }
    }

    pub(crate) fn finish(self) -> (Vec<Diagnostic>, DropPlan) { (self.diags, self.drops) }

    fn extras(&mut self, extras: &[Extra]) {
        for extra in extras {
            self.names.insert(extra.name.clone());
            self.declare(&extra.name, extra.ty.clone(), Kind::Extra, extra.mutable, &crate::types::dummy_span());
            self.frame.push((8, 8));
        }
    }

    /// Check a body; returns the size of its source frame.
    pub(crate) fn function(&mut self, extras: &[Extra], params: &[(&'a zorn_syntax::Param, Span)], ret: Ty, body: &'a Block) -> u64 {
        collect_names(body, &mut self.names);
        self.scopes.push(Vec::new());
        self.extras(extras);
        for (param, span) in params {
            self.names.insert(param.name.clone());
            let ty = if hashed(&param.ty) { Ty::Error } else { self.written(&param.ty) };
            if param.mode == Mode::Value && !self.model.is_copy(&ty) {
                self.report("E_NOT_COPY", &param.ty.span, format!("{} is owned and cannot be passed by value", ty.spelling()),
                    json!({"parameter": param.name, "type": ty.spelling()}));
            }
            self.frame.push(if matches!(param.mode, Mode::In | Mode::InOut) { (8, 8) } else { self.layout(&ty).unwrap_or((0, 1)) });
            // §5.3 rule 3: in and by-value parameters are immutable; inout and owning move ones are not.
            self.declare(&param.name, ty, Kind::Param(param.mode), matches!(param.mode, Mode::InOut | Mode::Move), span);
        }
        self.ret = ret;
        self.block(body, false);
        self.pop_scope();
        self.frame_size()
    }

    pub(crate) fn frame_size(&self) -> u64 {
        let (mut bytes, mut align) = (0u64, 1u64);
        for &(size, a) in &self.frame {
            bytes = bytes.next_multiple_of(a) + size;
            align = align.max(a);
        }
        bytes.next_multiple_of(align)
    }

    /// Check a standalone expression (an invariant or an `eval` unit).
    pub(crate) fn expression(&mut self, extras: &[Extra], e: &'a Expr, expected: Option<&Ty>, in_place: bool) -> Ty {
        self.scopes.push(Vec::new());
        self.extras(extras);
        let ty = self.value(e, expected, Ctx { in_place, consume: false });
        if let Some(expected) = expected { self.check(e, &ty, expected); }
        self.pop_scope();
        ty
    }

    // ----- diagnostics -----------------------------------------------------------------------

    fn report(&mut self, code: &'static str, span: &Span, message: impl Into<String>, details: Value) -> &mut Diagnostic {
        let mut d = error(code, span, message, details);
        if code.starts_with("W_") { d.severity = Severity::Warning; }
        self.diags.push(d);
        self.diags.last_mut().unwrap()
    }

    fn mismatch(&mut self, e: &Expr, found: &Ty, expected: &Ty) {
        let (found_s, expected_s) = (found.spelling(), expected.spelling());
        let castable = self.cast_valid(found, expected, false);
        let d = self.report("E_TYPE_MISMATCH", &e.span, format!("Expected {expected_s}, found {found_s}"),
            json!({"expected": expected_s, "found": found_s}));
        if castable {
            let description = format!("Convert explicitly with cast<{expected_s}>");
            d.fixes.push(Fix { span: at(&e.span, false), replacement: format!("cast<{expected_s}>("), description: description.clone() });
            d.fixes.push(Fix { span: at(&e.span, true), replacement: ")".into(), description });
        }
    }

    // Source types keep their generation for lowering; equal content identities
    // still denote the same language type when checking arguments, arrays or patterns.
    fn same_type(&self, a: &Ty, b: &Ty) -> bool {
        if a == b { return true; }
        if self.old.is_none() { return false; }
        match (a, b) {
            (Ty::Named { name, old: Some(hash) }, Ty::Named { name: other, old: None }) |
            (Ty::Named { name: other, old: None }, Ty::Named { name, old: Some(hash) }) =>
                name == other && self.model.types.get(name).is_some_and(|t| t.type_hash == *hash),
            (Ty::Array(x, n), Ty::Array(y, m)) => n == m && self.same_type(x, y),
            (Ty::Arena(x), Ty::Arena(y)) | (Ty::Seq(x), Ty::Seq(y)) | (Ty::Option(x), Ty::Option(y)) => self.same_type(x, y),
            (Ty::Handle(x), Ty::Handle(y)) => x.own_spelling() == y.own_spelling(),
            _ => false,
        }
    }

    /// Report a mismatch unless either side is poison.
    fn check(&mut self, e: &Expr, found: &Ty, expected: &Ty) -> bool {
        if found.is_error() || expected.is_error() || self.same_type(found, expected) { return true; }
        self.mismatch(e, found, expected);
        false
    }

    fn operator(&mut self, span: &Span, op: &str, ty: &Ty, wanted: &str) {
        self.report("E_TYPE_MISMATCH", span, format!("Operator {op} is not defined for {}", ty.spelling()),
            json!({"operator": op, "expected": wanted, "found": ty.spelling()}));
    }

    // ----- scopes, bindings and ownership -------------------------------------------------------

    fn lookup(&self, name: &str) -> Option<usize> {
        self.scopes.iter().rev().flat_map(|s| s.iter().rev()).copied().find(|&id| self.bindings[id].name == name)
    }

    fn declare(&mut self, name: &str, ty: Ty, kind: Kind, mutable: bool, span: &Span) -> usize {
        if let Some(previous) = self.lookup(name) {
            let at = &self.bindings[previous].span;
            let details = json!({"name": name, "previous": {"line": at.line, "col": at.col}});
            self.report("E_SHADOW", span, format!("{name} is already bound in this scope"), details);
        }
        let id = self.bindings.len();
        self.bindings.push(Binding { name: name.into(), ty, kind, mutable, span: span.clone(), loop_depth: self.loops.len(), used: false });
        self.life.push(Life::Live);
        self.scopes.last_mut().expect("scope").push(id);
        id
    }

    fn pop_scope(&mut self) {
        let ids = self.scopes.pop().expect("scope");
        if !self.warnings { return; }
        for id in ids {
            let b = &self.bindings[id];
            if b.used || b.name.starts_with('_') { continue; }
            let code = match b.kind { Kind::Extra => continue, Kind::Param(_) => "W_UNUSED_PARAM", _ => "W_UNUSED_VARIABLE" };
            let (span, name) = (b.span.clone(), b.name.clone());
            self.report(code, &span, format!("{name} is never used"), json!({"name": name}));
        }
    }

    fn owned_binding(&self, id: usize) -> bool {
        let b = &self.bindings[id];
        matches!(b.kind, Kind::Let | Kind::Pattern | Kind::Param(Mode::Move | Mode::Value)) && !b.ty.is_error() && !self.is_copy(&b.ty)
    }

    /// Live owned bindings of the scopes from `from` inward, in destruction order.
    fn live_owned(&self, from: usize) -> Vec<String> {
        self.scopes[from..].iter().rev().flat_map(|s| s.iter().rev())
            .filter(|&&id| self.life[id].is_live() && self.owned_binding(id))
            .map(|&id| self.bindings[id].name.clone()).collect()
    }

    fn restore(&mut self, snapshot: &[Life]) { self.life[..snapshot.len()].clone_from_slice(snapshot); }

    fn merge(&mut self, s: &Stmt, before: Vec<Life>, reachable: bool, paths: Vec<Vec<Life>>) {
        if paths.is_empty() {
            self.restore(&before);
            self.reachable = false;
            return;
        }
        let (joined, conflicts) = join(paths, before.len());
        self.restore(&joined);
        self.reachable = reachable;
        if !reachable { return; }
        for id in conflicts {
            let name = self.bindings[id].name.clone();
            self.report("E_CONDITIONAL_MOVE", &s.span, format!("{name} is moved on some paths but not on others"),
                json!({"name": name}));
        }
    }

    fn check_live(&mut self, id: usize, e: &Expr) {
        if let Life::Moved(at) = self.life[id].clone() && self.reachable {
            let name = self.bindings[id].name.clone();
            let details = json!({"name": name, "moved_at": {"line": at.line, "col": at.col}});
            self.report("E_USE_AFTER_MOVE", &e.span, format!("{name} was moved"), details);
            self.life[id] = Life::Poisoned;
        }
    }

    fn check_mutable(&mut self, path: &Path, span: &Span) {
        let b = &self.bindings[path.root];
        if b.mutable || b.ty.is_error() { return; }
        let what = match b.kind {
            Kind::Let => "an immutable let binding",
            Kind::Param(Mode::In) => "an in parameter",
            Kind::Param(_) => "a by-value parameter",
            Kind::Loop => "a loop variable",
            Kind::Pattern => "a pattern binding",
            Kind::Extra => "a read-only binding",
        };
        let fix = (b.kind == Kind::Let).then(|| b.span.clone());
        let name = b.name.clone();
        let d = self.report("E_MUTATE_IN", span, format!("Cannot mutate {} through {what} {name}", path.text),
            json!({"place": path.text, "binding": name, "binding_kind": what}));
        if let Some(span) = fix {
            d.fixes.push(Fix { span: at(&span, false), replacement: "mut ".into(), description: format!("Declare {name} as let mut") });
        }
    }

    fn type_model(&self, ty: &Ty) -> &Model {
        if ty.mentions_old() && let Some(old) = self.old { &old.model } else { self.model }
    }

    fn is_copy(&self, ty: &Ty) -> bool { self.type_model(ty).is_copy(ty) }

    fn cast_valid(&self, from: &Ty, to: &Ty, truncate: bool) -> bool {
        if truncate { return from.is_int() && to.is_int(); }
        (from.is_numeric() && to.is_numeric())
            || (*from == Ty::BOOL && to.is_int())
            || (self.type_model(from).is_c_enum(from) && *to == Ty::U32)
            || (*from == Ty::U32 && self.type_model(to).is_c_enum(to))
    }

    fn type_layout(&self, ty: &Ty) -> Option<&TypeLayout> {
        self.types.get(&ty.spelling()).or_else(|| {
            if ty.mentions_old() { self.old?.model.types.get(&ty.own_spelling()) } else { None }
        })
    }

    fn intern(&mut self, ty: &Ty) -> bool {
        if ty.is_error() { return false; }
        if !ty.mentions_old() {
            let known = intern(self.types, ty);
            if known && let Some(record) = &mut self.interned
                && !matches!(ty, Ty::Prim(_) | Ty::Named { .. } | Ty::Str | Ty::Void) {
                record.insert(ty.spelling());
            }
            return known;
        }
        if self.type_layout(ty).is_some() { return true; }
        let elem = match ty.element() {
            Some(elem) => elem,
            None => return false,
        };
        if !self.intern(elem) { return false; }
        // Intern using the original element identities, not the merged ones or qualified spellings.
        let mut table = TypeTable::new();
        let mut child = Some(elem);
        while let Some(ty) = child {
            let layout = self.type_layout(ty).unwrap();
            table.insert(layout.name.clone(), layout.clone());
            child = ty.element();
        }
        let ast = ast_type(ty).unwrap();
        if intern_type(&mut table, &ast).is_err() { return false; }
        self.types.insert(ty.spelling(), table.remove(&ty.own_spelling()).unwrap());
        true
    }

    fn inferred(&mut self, ty: Ty, span: &Span) -> Ty {
        if ty.is_error() { return ty; }
        if self.intern(&ty) { return ty; }
        self.report("E_TARGET_UNSUPPORTED", span, format!("Cannot lay out {}", ty.spelling()), json!({"type":ty.spelling()}));
        Ty::Error
    }

    fn layout(&self, ty: &Ty) -> Option<(u64, u64)> {
        self.type_layout(ty).map(|t| (u64::from(t.size), u64::from(t.align)))
    }

    fn set(&mut self, e: &Expr, ty: &Ty) {
        if !self.intern(ty) { return; }
        if let Some(&slot) = self.slot_of.get(&(e as *const Expr as usize)) { self.slots[slot] = Some(ty.spelling()); }
    }

    fn temp(&mut self, ty: &Ty) {
        if *ty == Ty::Str {
            self.frame.push((16, 8)); // ABI 1 zorn_str_t; the literal bytes are static.
        } else if let Some(layout) = self.layout(ty) {
            self.frame.push(layout);
        }
    }

    // ----- statements ----------------------------------------------------------------------------

    fn block(&mut self, b: &'a Block, new_scope: bool) -> bool {
        if new_scope { self.scopes.push(Vec::new()); }
        for s in &b.kind { self.stmt(s); }
        if self.reachable {
            let names = self.live_owned(self.scopes.len() - 1);
            if !names.is_empty() { self.drops.block_exits.insert(b.span.start, names); }
        }
        let falls_through = self.reachable;
        if new_scope { self.pop_scope(); }
        falls_through
    }

    fn with_hoist<T>(&mut self, s: Option<&'a Stmt>, f: impl FnOnce(&mut Self) -> T) -> T {
        let saved = std::mem::replace(&mut self.hoist, s);
        let result = f(self);
        self.hoist = saved;
        result
    }

    fn condition(&mut self, e: &'a Expr) {
        let ty = self.value(e, Some(&Ty::BOOL), OPERAND);
        self.check(e, &ty, &Ty::BOOL);
    }

    fn stmt(&mut self, s: &'a Stmt) {
        match &s.kind {
            StmtKind::Let { mutable, name, ty, value } => {
                let annotated = ty.as_ref().map(|t| self.written(t));
                let found = self.with_hoist(Some(s), |b| b.value(value, annotated.as_ref(), STORE));
                let ty = match annotated {
                    Some(annotated) => { self.check(value, &found, &annotated); annotated }
                    None => found,
                };
                self.frame_local(&ty);
                self.declare(name, ty, Kind::Let, *mutable, s.diagnostic_span());
            }
            StmtKind::Assign { place, op, value } => self.with_hoist(Some(s), |b| b.assign(s, place, *op, value)),
            StmtKind::If { cond, then, otherwise } => self.if_stmt(s, cond, then, otherwise.as_ref(), true),
            StmtKind::While { cond, body } => self.looping(|b| {
                b.with_hoist(None, |b| b.condition(cond));
                b.block(body, false);
            }),
            StmtKind::For { name, iter, body } => {
                let var = self.with_hoist(Some(s), |b| match iter {
                    ForIter::Range(lo, hi) => {
                        let (lt, ht) = b.pair(lo, hi, None);
                        if !lt.is_error() && !lt.is_int() {
                            b.report("E_TYPE_MISMATCH", &lo.span, format!("Range bounds must be integers, found {}", lt.spelling()),
                                json!({"expected": "an integer type", "found": lt.spelling()}));
                            return Ty::Error;
                        }
                        if !b.check(hi, &ht, &lt) { return Ty::Error; }
                        lt
                    }
                    ForIter::Handles(place) => {
                        let p = b.place(place, Access::Read);
                        match p.ty {
                            Ty::Arena(t) => Ty::Handle(t),
                            Ty::Error => Ty::Error,
                            other => {
                                b.report("E_TYPE_MISMATCH", &place.span, format!("handles needs an arena, found {}", other.spelling()),
                                    json!({"expected": "Arena<_>", "found": other.spelling()}));
                                Ty::Error
                            }
                        }
                    }
                });
                let var = self.inferred(var, &s.span);
                self.frame_local(&var);
                self.looping(|b| {
                    b.declare(name, var, Kind::Loop, false, s.diagnostic_span());
                    b.block(body, false);
                });
            }
            StmtKind::Match { value, arms } => self.match_stmt(s, value, &arms.kind),
            StmtKind::Return(value) => {
                let ret = self.ret.clone();
                match value {
                    Some(e) if ret == Ty::Void => {
                        self.with_hoist(Some(s), |b| b.expr(e, None, STORE));
                        self.report("E_TYPE_MISMATCH", &e.span, "A void function returns no value",
                            json!({"expected": "void", "found": "a value"}));
                    }
                    Some(e) => {
                        let found = self.with_hoist(Some(s), |b| b.value(e, Some(&ret), STORE));
                        self.check(e, &found, &ret);
                    }
                    None if ret != Ty::Void && !ret.is_error() => {
                        self.report("E_TYPE_MISMATCH", &s.span, format!("Expected a return value of type {}", ret.spelling()),
                            json!({"expected": ret.spelling(), "found": "void"}));
                    }
                    None => {}
                }
                self.jump(s, 0);
            }
            StmtKind::Break | StmtKind::Continue => {
                let from = self.loops.last().copied().unwrap_or(self.scopes.len());
                self.jump(s, from);
            }
            StmtKind::Assert(e) => self.with_hoist(Some(s), |b| b.condition(e)),
            StmtKind::Call(e) => {
                self.with_hoist(Some(s), |b| b.expr(e, None, OPERAND));
                // `exit(code);` ends the main block like `return;` (§10.6.5).
                if self.main && matches!(&e.kind, ExprKind::Call(q, _) if zorn_ir::is_exit(q)) { self.jump(s, 0); }
            }
        }
    }

    fn jump(&mut self, s: &Stmt, from: usize) {
        if self.reachable {
            let names = self.live_owned(from.min(self.scopes.len()));
            if !names.is_empty() { self.drops.jumps.insert(s.span.start, names); }
        }
        self.reachable = false;
    }

    fn frame_local(&mut self, ty: &Ty) {
        if let Some(layout) = self.layout(ty) { self.frame.push(layout); }
    }

    fn looping(&mut self, body: impl FnOnce(&mut Self)) {
        let before = self.life.clone();
        let reachable = self.reachable;
        self.scopes.push(Vec::new());
        self.loops.push(self.scopes.len() - 1);
        body(self);
        self.loops.pop();
        self.pop_scope();
        self.restore(&before);
        for id in std::mem::take(&mut self.loop_poison) {
            if id < before.len() { self.life[id] = Life::Poisoned; }
        }
        self.reachable = reachable;
    }

    fn if_stmt(&mut self, s: &'a Stmt, cond: &'a Expr, then: &'a Block, otherwise: Option<&'a Else>, hoist: bool) {
        self.with_hoist(hoist.then_some(s), |b| b.condition(cond));
        let before = self.life.clone();
        let reachable = self.reachable;
        let mut paths = Vec::new();
        if self.block(then, true) { paths.push(self.life.clone()); }
        self.restore(&before);
        self.reachable = reachable;
        match otherwise {
            Some(Else::Block(b)) => if self.block(b, true) { paths.push(self.life.clone()); },
            Some(Else::If(inner)) => {
                if let StmtKind::If { cond, then, otherwise } = &inner.kind {
                    self.if_stmt(inner, cond, then, otherwise.as_ref(), false);
                }
                if self.reachable { paths.push(self.life.clone()); }
            }
            None => paths.push(before.clone()),
        }
        self.merge(s, before, reachable, paths);
    }

    fn assign(&mut self, s: &'a Stmt, place: &'a Expr, op: AssignOp, value: &'a Expr) {
        let target = self.peek(place);
        let shift = matches!(op, AssignOp::Compound(BinaryOp::Shl | BinaryOp::Shr));
        let expected = if shift { Ty::U32 } else { target.clone() };
        let ctx = if op == AssignOp::Set { STORE } else { OPERAND };
        let found = self.value(value, Some(&expected), ctx);
        let p = self.place(place, Access::Write);
        if let Some(path) = &p.path { self.check_mutable(path, &place.span); }
        match op {
            AssignOp::Set => {
                self.check(value, &found, &p.ty);
                if !p.ty.is_error() && !self.is_copy(&p.ty) { self.drops.assignments.insert(s.span.start); }
            }
            AssignOp::Compound(op) => {
                if p.ty.is_error() { return; }
                if shift {
                    self.check(value, &found, &Ty::U32);
                    if !p.ty.is_int() { self.operator(&place.span, op_text(op), &p.ty, "an integer type"); }
                    return;
                }
                if !self.check(value, &found, &p.ty) { return; }
                if let Some(wanted) = arithmetic(op, &p.ty) {
                    self.operator(&place.span, op_text(op), &p.ty, wanted);
                } else {
                    self.divisor(op, value, &p.ty);
                }
            }
        }
    }

    fn match_stmt(&mut self, s: &'a Stmt, value: &'a Expr, arms: &'a [zorn_syntax::MatchArm]) {
        let ty = self.with_hoist(Some(s), |b| b.value(value, None, OPERAND));
        let variants: Option<Vec<String>> = match &ty {
            Ty::Option(_) => Some(vec!["Some".into(), "None".into()]),
            Ty::Named { name, old } if self.type_model(&ty).is_enum(&ty) => self.enum_variants(name, old.is_some()).cloned(),
            Ty::Error => None,
            _ => {
                self.report("E_TYPE_MISMATCH", &value.span, format!("match needs an enum or Option, found {}", ty.spelling()),
                    json!({"expected": "an enum or Option", "found": ty.spelling()}));
                None
            }
        };
        // A consuming match owns its scrutinee `move p`: it can bind owned payloads (§10.6.3).
        let consuming = matches!(&value.kind, ExprKind::Move(inner) if matches!(inner.kind, ExprKind::Name(_)))
            && !ty.is_error() && !self.is_copy(&ty);
        if consuming { self.drops.consumed.insert(s.span.start); }
        let before = self.life.clone();
        let reachable = self.reachable;
        let mut paths = Vec::new();
        let mut covered = BTreeSet::new();
        let mut wildcard = false;
        let mut valid = variants.is_some();
        for arm in arms {
            let (pattern, body) = &arm.kind;
            let mut payload = None;
            let case = match (pattern, &ty) {
                (Pattern::Wildcard, _) => None,
                (Pattern::Some(_), Ty::Option(t)) => { payload = Some((**t).clone()); Some("Some".to_string()) }
                (Pattern::None, Ty::Option(_)) => Some("None".into()),
                (Pattern::Variant(n, v), _) => {
                    let case = self.pattern_variant(arm, n, v, &ty, &mut valid);
                    if case.is_some() && let Some(declared) = self.type_model(&ty).payload(&n.name, v).map(Ty::spelling) {
                        self.report("E_VARIANT_PAYLOAD", &arm_pattern(arm, n, v), format!("{}::{v} carries a {declared} payload; match it with {}::{v}(x) or {}::{v}(_)", n.name, n.name, n.name),
                            json!({"enum": n.name, "variant": v, "payload": declared}));
                    }
                    case
                }
                (Pattern::VariantPayload(n, v, binder), _) => {
                    let case = self.pattern_variant(arm, n, v, &ty, &mut valid);
                    if case.is_some() {
                        match self.type_model(&ty).payload(&n.name, v).cloned() {
                            None => {
                                self.report("E_VARIANT_PAYLOAD", &arm_pattern(arm, n, v), format!("{}::{v} is a unit variant; match it without parentheses", n.name),
                                    json!({"enum": n.name, "variant": v, "payload": null}));
                            }
                            Some(p) if binder.is_some() && !consuming && !self.is_copy(&p) => {
                                let name = binder.clone().unwrap_or_default();
                                self.report("E_PARTIAL_MOVE", arm.diagnostic_span(),
                                    format!("{name} would move the owned {} payload out of {}; match on move of a whole binding to own it, or write {}::{v}(_)",
                                        p.spelling(), fmt_expr(value), n.name),
                                    json!({"place": fmt_expr(value), "variant": v, "binding": name, "type": p.spelling()}));
                                payload = Some(Ty::Error);
                            }
                            Some(p) => payload = Some(p),
                        }
                    }
                    case
                }
                (_, Ty::Error) => None,
                _ => {
                    valid = false;
                    let found = if matches!(pattern, Pattern::None) { "None" } else { "Some(_)" };
                    self.report("E_TYPE_MISMATCH", &arm.span, format!("Pattern {found} does not match {}", ty.spelling()),
                        json!({"expected": ty.spelling(), "found": found}));
                    None
                }
            };
            let duplicate = wildcard || case.as_ref().is_some_and(|c| !covered.insert(c.clone()));
            if matches!(pattern, Pattern::Wildcard) { wildcard = true; }
            if duplicate && reachable {
                self.report("E_MATCH_DUPLICATE_ARM", &arm.span, "This arm repeats a case already matched", json!({"case": case}));
            }
            self.restore(&before);
            self.reachable = reachable;
            self.scopes.push(Vec::new());
            if let Pattern::Some(name) | Pattern::VariantPayload(_, _, Some(name)) = pattern {
                let t = payload.unwrap_or(Ty::Error);
                self.frame_local(&t);
                self.declare(name, t, Kind::Pattern, false, arm.diagnostic_span());
            }
            if self.block(body, false) { paths.push(self.life.clone()); }
            self.pop_scope();
        }
        if let Some(variants) = variants.filter(|_| valid && !wildcard) {
            let missing: Vec<_> = variants.iter().filter(|v| !covered.contains(*v)).collect();
            if !missing.is_empty() {
                let list = missing.iter().map(|v| v.as_str()).collect::<Vec<_>>().join(", ");
                self.report("E_MATCH_NOT_EXHAUSTIVE", &s.span, format!("match does not cover {list}"), json!({"missing": missing}));
            }
        }
        self.merge(s, before, reachable, paths);
    }

    fn enum_variants(&self, name: &str, old: bool) -> Option<&Vec<String>> {
        if old { self.old?.model.enums.get(name) } else { self.model.enums.get(name) }
    }

    fn pattern_variant(&mut self, arm: &zorn_syntax::MatchArm, n: &NamedType, v: &str, ty: &Ty, valid: &mut bool) -> Option<String> {
        let hash_len = n.hash.as_ref().map_or(0, |h| h.len() + 1);
        let pattern = offset(&arm.span, 0, n.name.len() + hash_len + 2 + v.len());
        let name_span = arm.part(0).cloned().unwrap_or_else(|| offset(&arm.span, 0, n.name.len()));
        let enum_ty = self.variant_type(n, &name_span);
        if enum_ty.is_error() || ty.is_error() { *valid &= !enum_ty.is_error(); return None; }
        if !self.same_type(&enum_ty, ty) {
            *valid = false;
            self.report("E_TYPE_MISMATCH", &pattern, format!("Pattern of {} does not match {}", enum_ty.spelling(), ty.spelling()),
                json!({"expected": ty.spelling(), "found": enum_ty.spelling()}));
            return None;
        }
        let variants = self.enum_variants(&n.name, n.hash.is_some()).cloned().unwrap_or_default();
        if !variants.iter().any(|x| x == v) {
            *valid = false;
            let span = offset(&arm.span, n.name.len() + hash_len + 2, v.len());
            self.report("E_UNKNOWN_VARIANT", &span, format!("{} has no variant {v}", n.name),
                json!({"enum": n.name, "variant": v, "variants": variants}));
            return None;
        }
        Some(v.into())
    }

    /// Resolve a variant's type or a qualified annotation.
    fn variant_type(&mut self, n: &NamedType, span: &Span) -> Ty {
        match &n.hash {
            None => {
                let ty = self.model.named(&n.name);
                if ty.is_error() && self.unit {
                    self.report("E_UNKNOWN_TYPE", span, format!("Unknown type {}", n.name), json!({"name": n.name}));
                }
                ty
            }
            Some(prefix) => match self.old {
                None => {
                    self.report("E_MIGRATE_ONLY_SYNTAX", span, format!("{}#{prefix} names a type of the base program; it is only valid in a migrate block", n.name),
                        json!({"form": "old type", "name": n.name}));
                    Ty::Error
                }
                Some(old) => {
                    let ty = old.model.named(&n.name);
                    match &ty {
                        Ty::Named { old: Some(hash), .. } if hash.starts_with(prefix.as_str()) => ty,
                        _ => Ty::Error,
                    }
                }
            },
        }
    }

    /// The type named by a canonical spelling of the checked program, interned on demand.
    pub(crate) fn spelled(&mut self, spelling: &str) -> Ty {
        let unit = std::mem::replace(&mut self.unit, false);
        let ty = parse_type(spelling).map_or(Ty::Error, |t| self.written(&t));
        self.unit = unit;
        ty
    }

    pub(crate) fn copy_result(&mut self, annotation: &Type) -> Ty {
        let ty = self.written(annotation);
        if ty.is_error() || self.is_copy(&ty) { return ty; }
        self.report("E_NOT_COPY", &annotation.span, format!("A unit result must be Copy, found {}", ty.spelling()),
            json!({"type": ty.spelling(), "argument": "--returns"}));
        Ty::Error
    }

    /// Resolve a source type, including qualified base types in migration bodies.
    fn written(&mut self, ty: &Type) -> Ty {
        let elem = |b: &mut Self, t: &Type, code: &'static str, what: &str| {
            let e = b.written(t);
            if e.is_error() || b.is_copy(&e) { return e; }
            if b.unit {
                b.report(code, &t.span, format!("{what} elements must be Copy, found {}", e.spelling()), json!({"type": e.spelling()}));
            }
            Ty::Error
        };
        let resolved = match &ty.kind {
            TypeKind::Primitive(p) => return Ty::Prim(*p),
            TypeKind::Str => {
                if self.unit {
                    self.report("E_STR_NOT_STORABLE", &ty.span, "str exists only as a literal argument of a platform import",
                        json!({"type": "str"}));
                }
                return Ty::Error;
            }
            TypeKind::Named(n) => {
                if let Some(hash) = &n.hash {
                    return self.variant_type(n, &tail(&ty.span, hash.len() + 1));
                }
                let t = self.model.named(&n.name);
                if t.is_error() && self.unit {
                    self.report("E_UNKNOWN_TYPE", &ty.span, format!("Unknown type {}", n.name), json!({"name": n.name}));
                }
                return t;
            }
            TypeKind::Array(t, n) => {
                let e = self.written(t);
                match array_len(n) {
                    Ok(n) => Ty::Array(Box::new(e), n),
                    Err(error) => {
                        if self.unit {
                            self.report(error.code(), ty.diagnostic_span(), error.message(), error.details(n));
                        }
                        Ty::Error
                    }
                }
            }
            TypeKind::Arena(t) => Ty::Arena(Box::new(elem(self, t, "E_ARENA_ELEM_NOT_COPY", "Arena"))),
            TypeKind::Seq(t) => Ty::Seq(Box::new(self.written(t))),
            TypeKind::Option(t) => Ty::Option(Box::new(elem(self, t, "E_OPTION_ELEM_NOT_COPY", "Option"))),
            TypeKind::Handle(t) => Ty::Handle(Box::new(self.written(t))),
            TypeKind::Bytes => Ty::Bytes,
            TypeKind::String => Ty::String,
        };
        self.inferred(resolved, &ty.span)
    }


    // ----- expressions ---------------------------------------------------------------------------

    /// An expression that must produce a value (not a `void` call).
    fn value(&mut self, e: &'a Expr, expected: Option<&Ty>, ctx: Ctx) -> Ty {
        let ty = self.expr(e, expected, ctx);
        if ty != Ty::Void { return ty; }
        let expected = expected.map_or("a value".into(), Ty::spelling);
        self.report("E_TYPE_MISMATCH", &e.span, "A void call has no value", json!({"expected": expected, "found": "void"}));
        Ty::Error
    }

    fn expr(&mut self, e: &'a Expr, expected: Option<&Ty>, ctx: Ctx) -> Ty {
        let allow_str = std::mem::take(&mut self.in_str);
        let ty = match &e.kind {
            ExprKind::Integer(lit) => self.integer(e, lit, expected, false),
            ExprKind::Float(lit) => self.float(e, lit, expected),
            ExprKind::String(_) => {
                self.set(e, &Ty::Str);
                if allow_str { return Ty::Str; }
                self.report("E_STR_NOT_STORABLE", &e.span, "A string literal can only be passed to an in str parameter of a platform import or a text built-in; store text as a String (string_from)",
                    json!({"expected": expected.map(Ty::spelling)}));
                return Ty::Error;
            }
            ExprKind::Bool(_) => Ty::BOOL,
            ExprKind::Name(_) | ExprKind::Field(..) | ExprKind::Index(..) => {
                let p = self.place(e, Access::Read);
                self.read_place(e, &p.ty, ctx);
                return p.ty;
            }
            ExprKind::Call(q, args) => self.call(e, q, args, expected),
            ExprKind::Variant(n, v) => self.variant(e, n, v),
            ExprKind::VariantPayload(n, v, inner) => self.variant_payload(e, n, v, inner),
            ExprKind::Struct { name, fields, rest } => self.struct_literal(e, name, fields, rest.as_deref()),
            ExprKind::Array(items) => self.array(e, items, expected),
            ExprKind::Repeat(item, count) => {
                let elem = expected.and_then(|t| if let Ty::Array(t, _) = t { Some((**t).clone()) } else { None });
                let ty = self.value(item, elem.as_ref(), Ctx { in_place: false, consume: false });
                if let Some(elem) = &elem { self.check(item, &ty, elem); }
                if !self.is_copy(&ty) {
                    self.report("E_NOT_COPY", &item.span, format!("The element of a repeat array must be Copy, found {}", ty.spelling()),
                        json!({"type": ty.spelling()}));
                    Ty::Error
                } else {
                    match array_len(count) {
                        Ok(n) => self.inferred(Ty::Array(Box::new(ty), n), &e.span),
                        Err(error) => {
                            if self.unit {
                                self.report(error.code(), e.diagnostic_span(), error.message(), error.details(count));
                            }
                            Ty::Error
                        }
                    }
                }
            }
            ExprKind::ContextRepeat(item) => self.context_repeat(e, item, expected),
            ExprKind::Cast { truncate, ty, value } => {
                let target = self.written(ty);
                let found = self.value(value, None, OPERAND);
                if !target.is_error() && !found.is_error() && !self.cast_valid(&found, &target, *truncate) {
                    let kind = if *truncate { "truncate" } else { "cast" };
                    self.report("E_CAST_INVALID", &e.span, format!("Cannot {kind} {} to {}", found.spelling(), target.spelling()),
                        json!({"from": found.spelling(), "to": target.spelling(), "conversion": kind}));
                }
                target
            }
            ExprKind::Some(inner) => {
                let elem = expected.and_then(|t| if let Ty::Option(t) = t { Some((**t).clone()) } else { None });
                let ty = self.value(inner, elem.as_ref(), STORE);
                if let Some(elem) = &elem { self.check(inner, &ty, elem); }
                if ty.is_error() {
                    Ty::Error
                } else if !self.is_copy(&ty) {
                    self.report("E_OPTION_ELEM_NOT_COPY", &inner.span, format!("Option payloads must be Copy, found {}", ty.spelling()),
                        json!({"type": ty.spelling()}));
                    Ty::Error
                } else {
                    self.inferred(Ty::Option(Box::new(ty)), &e.span)
                }
            }
            ExprKind::None => match expected {
                Some(t @ Ty::Option(_)) => t.clone(),
                Some(t) if t.is_error() => Ty::Error,
                Some(t) => {
                    self.report("E_TYPE_MISMATCH", &e.span, format!("Expected {}, found an Option", t.spelling()),
                        json!({"expected": t.spelling(), "found": "Option<_>"}));
                    Ty::Error
                }
                None => {
                    self.report("E_TYPE_ANNOTATION_NEEDED", &e.span, "The Option type of None is not known here",
                        json!({"expression": "None"}));
                    Ty::Error
                }
            },
            ExprKind::Migrate(inner) => self.migrate(e, inner, expected),
            ExprKind::Move(place) => self.move_expr(e, place),
            ExprKind::Unary(op, inner) => self.unary(e, *op, inner, expected),
            ExprKind::Binary(op, l, r) => self.binary(e, *op, l, r, expected),
        };
        self.set(e, &ty);
        // A unit variant of a payload enum is an aggregate built in a temporary, like a struct.
        let aggregate_variant = matches!(e.kind, ExprKind::Variant(..)) && self.type_model(&ty).is_payload_enum(&ty);
        if !ctx.in_place && (needs_temp(e) || aggregate_variant) { self.temp(&ty); }
        ty
    }

    /// `[e; _]` (§10.3): only a concrete expected `[T; N]` supplies the count. `e` is checked
    /// against `T` and its `Copy` value repeated exactly as by `[e; N]`.
    fn context_repeat(&mut self, e: &Expr, item: &'a Expr, expected: Option<&Ty>) -> Ty {
        const ELEMENT: Ctx = Ctx { in_place: false, consume: false };
        let (elem, count) = match expected {
            Some(Ty::Array(elem, n)) => ((**elem).clone(), *n),
            Some(t) => {
                // Still check the element, so its own diagnostics and uses are reported.
                self.value(item, None, ELEMENT);
                if !t.is_error() {
                    self.report("E_TYPE_MISMATCH", &e.span, format!("Expected {}, found an array", t.spelling()),
                        json!({"expected": t.spelling(), "found": "[_; _]"}));
                }
                return Ty::Error;
            }
            None => {
                self.value(item, None, ELEMENT);
                self.report("E_TYPE_ANNOTATION_NEEDED", &e.span,
                    "The array type of [e; _] is not known here; only a concrete expected [T; N] supplies the count",
                    json!({"expression": "[_; _]"}));
                return Ty::Error;
            }
        };
        let ty = self.value(item, Some(&elem), ELEMENT);
        if !self.check(item, &ty, &elem) || ty.is_error() { return Ty::Error; }
        if !self.is_copy(&ty) {
            self.report("E_NOT_COPY", &item.span, format!("The element of a repeat array must be Copy, found {}", ty.spelling()),
                json!({"type": ty.spelling()}));
            return Ty::Error;
        }
        self.inferred(Ty::Array(Box::new(ty), count), &e.span)
    }

    fn integer(&mut self, e: &Expr, lit: &IntegerLiteral, expected: Option<&Ty>, negated: bool) -> Ty {
        let p = lit.suffix.or_else(|| expected.and_then(Ty::prim).filter(|p| is_int(*p))).unwrap_or(Primitive::I64);
        if !negated && !consts::int_fits(lit, p, false) {
            self.report("E_LITERAL_RANGE", &e.span, format!("The literal does not fit {}", p.spelling()),
                json!({"type": p.spelling(), "digits": lit.digits}));
        }
        Ty::Prim(p)
    }

    fn float(&mut self, e: &Expr, lit: &FloatLiteral, expected: Option<&Ty>) -> Ty {
        let p = lit.suffix.or_else(|| expected.and_then(Ty::prim).filter(|p| matches!(p, Primitive::F32 | Primitive::F64)))
            .unwrap_or(Primitive::F64);
        if !consts::float_fits(&lit.decimal, p) {
            self.report("E_LITERAL_RANGE", &e.span, format!("The literal is not a finite {} value", p.spelling()),
                json!({"type": p.spelling(), "literal": lit.decimal}));
        }
        Ty::Prim(p)
    }

    fn unary(&mut self, e: &'a Expr, op: UnaryOp, inner: &'a Expr, expected: Option<&Ty>) -> Ty {
        match op {
            UnaryOp::Not => {
                let ty = self.value(inner, Some(&Ty::BOOL), OPERAND);
                if self.check(inner, &ty, &Ty::BOOL) { ty } else { Ty::Error }
            }
            UnaryOp::Neg => {
                let ty = match &inner.kind {
                    ExprKind::Integer(lit) => {
                        let ty = self.integer(inner, lit, expected, true);
                        self.set(inner, &ty);
                        let p = ty.prim().unwrap_or(Primitive::I64);
                        if is_signed(p) && !consts::int_fits(lit, p, true) {
                            self.report("E_LITERAL_RANGE", &e.span, format!("The literal does not fit {}", p.spelling()),
                                json!({"type": p.spelling(), "digits": format!("-{}", lit.digits)}));
                        }
                        ty
                    }
                    _ => self.value(inner, expected, OPERAND),
                };
                if ty.is_error() || ty.prim().is_some_and(is_signed) { return ty; }
                self.operator(&e.span, "-", &ty, "a signed integer or float type");
                Ty::Error
            }
            UnaryOp::BitNot => {
                let ty = self.value(inner, expected, OPERAND);
                if ty.is_error() || ty.is_int() { return ty; }
                self.operator(&e.span, "~", &ty, "an integer type");
                Ty::Error
            }
        }
    }

    /// Type two operands that must agree; an untyped literal side takes the other side's type.
    fn pair(&mut self, l: &'a Expr, r: &'a Expr, expected: Option<&Ty>) -> (Ty, Ty) {
        if flexible(l) && !flexible(r) {
            let rt = self.value(r, expected, OPERAND);
            let lt = self.value(l, Some(&rt).filter(|t| !t.is_error()).or(expected), OPERAND);
            (lt, rt)
        } else {
            let lt = self.value(l, expected, OPERAND);
            let rt = self.value(r, Some(&lt).filter(|t| !t.is_error()).or(expected), OPERAND);
            (lt, rt)
        }
    }

    fn binary(&mut self, e: &'a Expr, op: BinaryOp, l: &'a Expr, r: &'a Expr, expected: Option<&Ty>) -> Ty {
        use BinaryOp::*;
        match op {
            And | Or => {
                self.condition(l);
                let before = self.life.clone();
                self.conditional += 1;
                self.condition(r);
                self.conditional -= 1;
                let after = self.life.clone();
                let (joined, conflicts) = join(vec![before, after], self.life.len());
                self.life = joined;
                if self.reachable {
                    for id in conflicts {
                        let name = self.bindings[id].name.clone();
                        self.report("E_CONDITIONAL_MOVE", &e.span, format!("{name} is moved only when the right operand is evaluated"),
                            json!({"name": name}));
                    }
                }
                Ty::BOOL
            }
            Shl | Shr => {
                let lt = self.value(l, expected, OPERAND);
                let rt = self.value(r, Some(&Ty::U32), OPERAND);
                let amount = self.check(r, &rt, &Ty::U32);
                if lt.is_error() { return Ty::Error; }
                if !lt.is_int() {
                    self.operator(&e.span, op_text(op), &lt, "an integer type");
                    return Ty::Error;
                }
                if amount { lt } else { Ty::Error }
            }
            _ => {
                let comparison = matches!(op, Eq | Ne | Lt | Le | Gt | Ge);
                let swapped = flexible(l) && !flexible(r);
                let (lt, rt) = self.pair(l, r, if comparison { None } else { expected });
                let (first, second, second_ty) = if swapped { (&rt, l, &lt) } else { (&lt, r, &rt) };
                if !self.check(second, second_ty, first) || lt.is_error() { return Ty::Error; }
                let wanted = if comparison {
                    let equality = matches!(op, Eq | Ne)
                        && (lt == Ty::BOOL || matches!(lt, Ty::Handle(_)) || self.type_model(&lt).is_c_enum(&lt));
                    (!lt.is_numeric() && !equality).then_some(if matches!(op, Eq | Ne) {
                        "a number, bool, enum or handle type"
                    } else {
                        "a number type"
                    })
                } else {
                    arithmetic(op, &lt)
                };
                if let Some(wanted) = wanted {
                    self.operator(&e.span, op_text(op), &lt, wanted);
                    return Ty::Error;
                }
                if comparison { return Ty::BOOL; }
                self.divisor(op, r, &lt);
                lt
            }
        }
    }

    fn const_int(&self, e: &Expr, ty: Primitive) -> Option<i128> {
        consts::const_int(e, ty, &|operand| {
            // Conversion operands are checked without an expected type.
            let slot = *self.slot_of.get(&(operand as *const Expr as usize))?;
            use Primitive::*;
            match self.slots[slot].as_deref()? {
                "i8" => Some(I8), "i16" => Some(I16), "i32" => Some(I32), "i64" => Some(I64),
                "u8" => Some(U8), "u16" => Some(U16), "u32" => Some(U32), "u64" => Some(U64),
                "usize" => Some(Usize),
                _ => None,
            }
        })
    }

    fn divisor(&mut self, op: BinaryOp, r: &Expr, ty: &Ty) {
        if !matches!(op, BinaryOp::Div | BinaryOp::Rem) { return; }
        if let Some(p) = ty.prim().filter(|p| is_int(*p)) && self.const_int(r, p) == Some(0) {
            self.report("E_DIV_ZERO_CONST", &r.span, "Division by a constant zero", json!({"operator": op_text(op)}));
        }
    }

    fn variant(&mut self, e: &Expr, n: &NamedType, v: &str) -> Ty {
        let ty = self.variant_type(n, e.part(0).unwrap_or(&e.span));
        if ty.is_error() { return Ty::Error; }
        let Some(variants) = self.enum_variants(&n.name, n.hash.is_some()).cloned() else {
            self.report("E_UNKNOWN_VARIANT", &tail(&e.span, v.len()), format!("{} is not an enum", n.name),
                json!({"enum": n.name, "variant": v, "variants": []}));
            return Ty::Error;
        };
        if variants.iter().any(|x| x == v) {
            if let Some(payload) = self.type_model(&ty).payload(&n.name, v).map(Ty::spelling) {
                self.report("E_VARIANT_PAYLOAD", &e.span, format!("{}::{v} carries a {payload} payload; write {}::{v}(…)", n.name, n.name),
                    json!({"enum": n.name, "variant": v, "payload": payload}));
            }
            return ty;
        }
        self.report("E_UNKNOWN_VARIANT", &tail(&e.span, v.len()), format!("{} has no variant {v}", n.name),
            json!({"enum": n.name, "variant": v, "variants": variants}));
        Ty::Error
    }

    /// `Name::V(e)`: the payload is checked against the declared payload type like a by-value
    /// argument, so an owned place must be moved (§10.6.3).
    fn variant_payload(&mut self, e: &Expr, n: &NamedType, v: &str, inner: &'a Expr) -> Ty {
        let ty = self.variant_type(n, e.part(0).unwrap_or(&e.span));
        let hash_len = n.hash.as_ref().map_or(0, |h| h.len() + 1);
        let variant_span = offset(&e.span, n.name.len() + hash_len + 2, v.len());
        let variants = if ty.is_error() { None } else { self.enum_variants(&n.name, n.hash.is_some()).cloned() };
        let known = variants.as_ref().is_some_and(|vs| vs.iter().any(|x| x == v));
        let payload = if known { self.type_model(&ty).payload(&n.name, v).cloned() } else { None };
        let found = self.value(inner, payload.as_ref(), STORE);
        if ty.is_error() { return Ty::Error; }
        let Some(variants) = variants else {
            self.report("E_UNKNOWN_VARIANT", &variant_span, format!("{} is not an enum", n.name),
                json!({"enum": n.name, "variant": v, "variants": []}));
            return Ty::Error;
        };
        if !known {
            self.report("E_UNKNOWN_VARIANT", &variant_span, format!("{} has no variant {v}", n.name),
                json!({"enum": n.name, "variant": v, "variants": variants}));
            return Ty::Error;
        }
        match payload {
            Some(payload) => { self.check(inner, &found, &payload); }
            None => {
                self.report("E_VARIANT_PAYLOAD", &e.span, format!("{}::{v} is a unit variant and carries no payload", n.name),
                    json!({"enum": n.name, "variant": v, "payload": null}));
            }
        }
        ty
    }

    fn struct_literal(&mut self, e: &'a Expr, name: &str, fields: &'a [(String, Expr)], rest: Option<&str>) -> Ty {
        let declared = self.model.structs.get(name).cloned();
        let mut seen = BTreeSet::new();
        for (i, (field, value)) in fields.iter().enumerate() {
            let span = e.part(i).cloned().unwrap_or_else(|| value.span.clone());
            let ty = declared.as_ref().and_then(|d| d.iter().find(|(f, _)| f == field)).map(|(_, t)| t.clone());
            if !seen.insert(field.as_str()) {
                self.report("E_DUPLICATE_FIELD", &span, format!("Field {field} is initialized twice"), json!({"struct": name, "field": field}));
                self.value(value, ty.as_ref(), STORE);
            } else if let Some(ty) = ty {
                let found = self.value(value, Some(&ty), STORE);
                self.check(value, &found, &ty);
            } else {
                if let Some(d) = &declared {
                    let known: Vec<_> = d.iter().map(|(f, _)| f.as_str()).collect();
                    self.report("E_UNKNOWN_FIELD", &span, format!("{name} has no field {field}"),
                        json!({"type": name, "field": field, "fields": known}));
                }
                self.value(value, None, STORE);
            }
        }
        let Some(declared) = declared else {
            if self.model.enums.contains_key(name) {
                self.report("E_TYPE_MISMATCH", &e.span, format!("{name} is an enum, not a struct"), json!({"expected": "a struct", "found": name}));
            } else if self.unit {
                self.report("E_UNKNOWN_TYPE", &e.span, format!("Unknown type {name}"), json!({"name": name}));
            }
            return Ty::Error;
        };
        let missing: Vec<_> = declared.iter().filter(|(f, _)| !seen.contains(f.as_str())).collect();
        if let Some(rest) = rest {
            let span = e.part(fields.len()).cloned().unwrap_or_else(|| e.span.clone());
            self.rest(e, &span, rest, &missing);
        } else if !missing.is_empty() {
            let names: Vec<_> = missing.iter().map(|(f, _)| f.as_str()).collect();
            self.report("E_MISSING_FIELD", &e.span, format!("{name} literal is missing {}", names.join(", ")),
                json!({"struct": name, "missing": names}));
        }
        Ty::named(name)
    }

    /// `..old`: every remaining field is derived from the base-program value of the same name.
    fn rest(&mut self, e: &Expr, span: &Span, rest: &str, missing: &[&(String, Ty)]) {
        let Some(old) = self.old else {
            self.report("E_MIGRATE_ONLY_SYNTAX", span, format!("..{rest} is only valid in a migrate block"),
                json!({"form": "struct spread", "name": rest}));
            return;
        };
        let Some(id) = self.lookup(rest) else {
            self.report("E_UNKNOWN_NAME", span, format!("Unknown name {rest}"), json!({"name": rest}));
            return;
        };
        self.bindings[id].used = true;
        self.check_live(id, e);
        let source = &self.bindings[id].ty;
        let fields = match source {
            Ty::Named { name, old: Some(_) } => old.model.structs.get(name),
            Ty::Error => return,
            _ => None,
        };
        let Some(fields) = fields else {
            self.report("E_TYPE_MISMATCH", span, format!("..{rest} needs a struct of the base program, found {}", source.spelling()),
                json!({"expected": "a base-program struct", "found": source.spelling()}));
            return;
        };
        let mut underivable = Vec::new();
        let mut failures = serde_json::Map::new();
        for (field, to) in missing.iter().copied().filter(|(_, ty)| !ty.is_error()) {
            let result = if let Some((_, from)) = fields.iter().find(|(f, _)| f == field) {
                self.convert(e, Some(field), from, to)
            } else {
                Err(json!({"reason":"missing", "to":to.spelling()}))
            };
            if let Err(details) = result && !details.is_null() {
                underivable.push(field);
                failures.insert(field.clone(), details);
            }
        }
        if !underivable.is_empty() {
            self.report("E_MIGRATE_UNDERIVABLE", span, format!("No migration derives {}", underivable.iter().map(|f| f.as_str()).collect::<Vec<_>>().join(", ")),
                json!({"fields": underivable, "failures": failures}));
        }
    }

    fn convert(&self, e: &Expr, field: Option<&str>, from: &Ty, to: &Ty) -> Result<(), Value> {
        if from.is_error() || to.is_error() { return Ok(()); }
        if let Some(plan) = self.conversion {
            let slot = self.slot_of[&(e as *const Expr as usize)];
            return plan(slot, field, from, to);
        }
        if matches!((from, to), (Ty::Prim(a), Ty::Prim(b)) if a == b)
            || self.old.is_some_and(|old| (old.converts)(&from.own_spelling(), &to.spelling()))
        {
            Ok(())
        } else {
            Err(json!({"from": from.own_spelling(), "to": to.spelling()}))
        }
    }

    fn migrate(&mut self, e: &'a Expr, inner: &'a Expr, expected: Option<&Ty>) -> Ty {
        if self.old.is_none() {
            self.report("E_MIGRATE_ONLY_SYNTAX", &e.span, "migrate(…) is only valid in a migrate block", json!({"form": "migrate"}));
            return Ty::Error;
        }
        let (mark_inout, mark_move) = (self.inouts.len(), self.moves.len());
        let p = self.place(inner, Access::Deferred);
        if let Some(path) = p.path {
            let moved_here = self.moves[mark_move..].iter().any(|(id, _)| *id == path.root);
            if !moved_here && let Some(root) = root_name(inner) { self.check_live(path.root, root); }
            self.exclusivity("migrate", &[(0, path, Mode::In)], std::slice::from_ref(&inner.span), mark_inout, mark_move);
        }
        let Some(target) = expected.filter(|t| !t.is_error()).cloned() else {
            if expected.is_none() {
                self.report("E_TYPE_ANNOTATION_NEEDED", &e.span, "The target type of migrate(…) is not known here", json!({"expression": "migrate"}));
            }
            return Ty::Error;
        };
        if let Err(details) = self.convert(e, None, &p.ty, &target) && !details.is_null() {
            self.report("E_MIGRATE_UNDERIVABLE", &e.span, format!("No migration from {} to {}", p.ty.own_spelling(), target.spelling()),
                details);
        }
        target
    }

    fn array(&mut self, e: &Expr, items: &'a [Expr], expected: Option<&Ty>) -> Ty {
        let mut elem = expected.and_then(|t| if let Ty::Array(t, _) = t { Some((**t).clone()) } else { None });
        let first = if elem.is_none() { items.iter().position(|i| !flexible(i)).filter(|&k| k > 0) } else { None };
        let mut tys = vec![None; items.len()];
        if let Some(k) = first {
            let ty = self.value(&items[k], None, STORE);
            elem = Some(ty.clone());
            tys[k] = Some(ty);
        }
        for (i, item) in items.iter().enumerate() {
            if tys[i].is_some() { continue; }
            let ty = self.value(item, elem.as_ref(), STORE);
            match &elem {
                Some(t) => { self.check(item, &ty, t); }
                None => elem = Some(ty.clone()),
            }
            tys[i] = Some(ty);
        }
        match elem {
            Some(t) if !t.is_error() && tys.iter().flatten().all(|x| x.is_error() || self.same_type(x, &t)) => {
                self.inferred(Ty::Array(Box::new(t), items.len() as u32), &e.span)
            }
            _ => Ty::Error,
        }
    }

    fn move_expr(&mut self, e: &'a Expr, place: &'a Expr) -> Ty {
        let ExprKind::Name(name) = &place.kind else {
            let extent = self.is_extent(place);
            let p = self.place(place, Access::Read);
            if extent && !p.ty.is_error() {
                // §10.3: an extent is a computed Copy value, not owned storage.
                let d = self.report("E_TYPE_MISMATCH", &e.span, format!("move applies to owned values; {} is a computed usize", fmt_expr(place)),
                    json!({"expected": "an owned type", "found": p.ty.spelling()}));
                d.fixes.push(Fix { span: between(&e.span, &place.span), replacement: String::new(), description: "Remove move".into() });
            } else if !p.ty.is_error() {
                self.report("E_PARTIAL_MOVE", &e.span, "Only whole bindings can be moved; use swap to exchange an owned part",
                    json!({"place": fmt_expr(place)}));
            }
            return p.ty;
        };
        let Some(id) = self.lookup(name) else {
            self.report("E_UNKNOWN_NAME", &place.span, format!("Unknown name {name}"), json!({"name": name}));
            return Ty::Error;
        };
        self.bindings[id].used = true;
        let ty = self.bindings[id].ty.clone();
        self.set(place, &ty);
        if ty.is_error() { return ty; }
        let kind = self.bindings[id].kind;
        if !matches!(kind, Kind::Let | Kind::Pattern | Kind::Param(Mode::Move | Mode::Value)) {
            self.report("E_PARTIAL_MOVE", &e.span, format!("Cannot move out of borrowed {name}"), json!({"place": name}));
            return ty;
        }
        if self.is_copy(&ty) {
            let d = self.report("E_TYPE_MISMATCH", &e.span, format!("move applies to owned values; {} is Copy", ty.spelling()),
                json!({"expected": "an owned type", "found": ty.spelling()}));
            d.fixes.push(Fix { span: between(&e.span, &place.span), replacement: String::new(), description: "Remove move".into() });
            return ty;
        }
        match self.life[id].clone() {
            Life::Moved(_) => self.check_live(id, place),
            Life::Poisoned => {}
            Life::Live if self.bindings[id].loop_depth < self.loops.len() => {
                if self.reachable {
                    self.report("E_MOVE_IN_LOOP", &e.span, format!("{name} is declared outside the loop and cannot be moved inside it"),
                        json!({"name": name}));
                }
                self.life[id] = Life::Poisoned;
                self.loop_poison.push(id);
            }
            Life::Live => {
                self.life[id] = Life::Moved(e.span.clone());
                self.moves.push((id, e.span.clone()));
            }
        }
        ty
    }

    /// Ownership of a place used as a value.
    fn read_place(&mut self, e: &Expr, ty: &Ty, ctx: Ctx) {
        if !ctx.consume || ty.is_error() || self.is_copy(ty) { return; }
        let movable = match &e.kind {
            ExprKind::Name(n) => self.lookup(n).is_some_and(|id| matches!(self.bindings[id].kind, Kind::Let | Kind::Pattern | Kind::Param(Mode::Move))),
            _ => false,
        };
        if movable {
            let d = self.report("E_MOVE_REQUIRED", &e.span, format!("{} is owned; write move to transfer it", fmt_expr(e)),
                json!({"place": fmt_expr(e), "type": ty.spelling()}));
            d.fixes.push(Fix { span: at(&e.span, false), replacement: "move ".into(), description: "Transfer ownership with move".into() });
        } else {
            self.report("E_NOT_COPY", &e.span, format!("{} is owned and cannot be copied out of {}", ty.spelling(), fmt_expr(e)),
                json!({"place": fmt_expr(e), "type": ty.spelling()}));
        }
    }

    /// Statically resolve the type of an assignment target before its right side is checked.
    fn peek(&self, e: &Expr) -> Ty {
        match &e.kind {
            ExprKind::Name(n) => self.lookup(n).map_or(Ty::Error, |id| self.bindings[id].ty.clone()),
            ExprKind::Field(base, f) => match self.peek(base) {
                Ty::Array(..) if f == EXTENT && is_place(base) => Ty::USIZE,
                Ty::Named { name, old } => self.fields(&name, old.is_some()).and_then(|fs| fs.iter().find(|(x, _)| x == f).map(|(_, t)| t.clone()))
                    .unwrap_or(Ty::Error),
                _ => Ty::Error,
            },
            ExprKind::Index(base, _) => match self.peek(base) { Ty::Array(t, _) | Ty::Arena(t) | Ty::Seq(t) => *t, _ => Ty::Error },
            _ => Ty::Error,
        }
    }

    /// `p.len` on a fixed-array place: a computed `usize`, never addressable storage (§10.3).
    fn is_extent(&self, e: &Expr) -> bool {
        matches!(&e.kind, ExprKind::Field(base, f) if f == EXTENT && is_place(base) && matches!(self.peek(base), Ty::Array(..)))
    }

    /// The extent of an array whose place `base` has already been resolved: its index effects and
    /// checks ran, its elements are neither read nor moved, and no borrow path is recorded.
    fn extent_place(&mut self, e: &'a Expr, base: &'a Expr, base_ty: &Ty, access: Access) -> Place {
        let text = fmt_expr(e);
        if !is_place(base) {
            let found = base_ty.spelling();
            self.report("E_TYPE_MISMATCH", &base.span, format!("{EXTENT} needs a fixed-array place; {} is an array-valued temporary", fmt_expr(base)),
                json!({"expected": "a fixed-array place", "found": found}));
            self.set(e, &Ty::Error);
            return Place { ty: Ty::Error, path: None };
        }
        match access {
            Access::Write => {
                self.report("E_MUTATE_IN", &e.span, format!("Cannot mutate {text}: the extent of a fixed array is read-only"),
                    json!({"place": text, "binding_kind": "an array extent"}));
            }
            // A borrow of the extent borrows a scalar temporary, not array storage.
            Access::Deferred => self.temp(&Ty::USIZE),
            Access::Read => {}
        }
        self.set(e, &Ty::USIZE);
        Place { ty: Ty::USIZE, path: None }
    }

    fn fields(&self, name: &str, old: bool) -> Option<&Vec<(String, Ty)>> {
        if old { self.old?.model.structs.get(name) } else { self.model.structs.get(name) }
    }

    fn place(&mut self, e: &'a Expr, access: Access) -> Place {
        match &e.kind {
            ExprKind::Name(n) => {
                let Some(id) = self.lookup(n) else {
                    self.report("E_UNKNOWN_NAME", &e.span, format!("Unknown name {n}"), json!({"name": n}));
                    return Place { ty: Ty::Error, path: None };
                };
                self.bindings[id].used = true;
                if access != Access::Deferred { self.check_live(id, e); }
                let ty = self.bindings[id].ty.clone();
                self.set(e, &ty);
                Place { ty, path: Some(Path { root: id, steps: Vec::new(), text: n.clone() }) }
            }
            ExprKind::Field(base, field) => {
                // Borrowing an extent reads the underlying place now, not at call entry.
                let base_access = if access == Access::Deferred && self.is_extent(e) { Access::Read } else { access };
                let Place { ty: base_ty, mut path } = self.place(base, base_access);
                if let Ty::Array(..) = base_ty && field == EXTENT {
                    return self.extent_place(e, base, &base_ty, access);
                }
                let ty = match &base_ty {
                    Ty::Error => Ty::Error,
                    Ty::Named { name, old } if self.fields(name, old.is_some()).is_some() => {
                        let fields = self.fields(name, old.is_some()).cloned().unwrap_or_default();
                        match fields.iter().find(|(f, _)| f == field) {
                            Some((_, t)) => t.clone(),
                            None => {
                                let known: Vec<_> = fields.iter().map(|(f, _)| f.clone()).collect();
                                self.report("E_UNKNOWN_FIELD", &tail(&e.span, field.len()), format!("{name} has no field {field}"),
                                    json!({"type": name, "field": field, "fields": known}));
                                Ty::Error
                            }
                        }
                    }
                    other => {
                        self.report("E_UNKNOWN_FIELD", &tail(&e.span, field.len()), format!("{} has no fields", other.spelling()),
                            json!({"type": other.spelling(), "field": field, "fields": []}));
                        Ty::Error
                    }
                };
                if let Some(p) = &mut path {
                    p.steps.push(Step::Field(field.clone()));
                    p.text = format!("{}.{field}", p.text);
                }
                self.set(e, &ty);
                Place { ty, path }
            }
            ExprKind::Index(base, index) => {
                let Place { ty: base_ty, mut path } = self.place(base, access);
                let (elem, wanted) = match &base_ty {
                    Ty::Array(t, _) | Ty::Seq(t) => ((**t).clone(), Some(Ty::USIZE)),
                    Ty::Arena(t) => ((**t).clone(), Some(Ty::Handle(t.clone()))),
                    Ty::Error => (Ty::Error, None),
                    other => {
                        self.report("E_TYPE_MISMATCH", &base.span, format!("Only arrays, arenas and sequences can be indexed, found {}", other.spelling()),
                            json!({"expected": "an array, arena or sequence", "found": other.spelling()}));
                        (Ty::Error, None)
                    }
                };
                let found = self.value(index, wanted.as_ref(), OPERAND);
                if let Some(wanted) = &wanted && self.check(index, &found, wanted)
                    && let Ty::Array(_, n) = base_ty
                    && let Some(i) = self.const_int(index, Primitive::Usize)
                    && i >= i128::from(n)
                {
                    self.report("E_INDEX_OOB_CONST", &index.span, format!("Index {i} is out of bounds for length {n}"),
                        json!({"index": i as u64, "length": n}));
                }
                // §4.7: the place is resolved only after its index expressions, so a move
                // of the root during them makes this access a use after move (§5.2).
                // Deferred borrows report such a move as E_ALIAS_CONFLICT in `exclusivity`.
                if access != Access::Deferred && let Some(p) = &path && let Some(root) = root_name(e) {
                    self.check_live(p.root, root);
                }
                if let Some(p) = &mut path {
                    p.steps.push(Step::Index);
                    p.text = format!("{}[{}]", p.text, fmt_expr(index));
                }
                self.set(e, &elem);
                Place { ty: elem, path }
            }
            _ => Place { ty: self.value(e, None, OPERAND), path: None },
        }
    }

    // ----- calls -----------------------------------------------------------------------------

    fn call(&mut self, e: &'a Expr, q: &QName, args: &'a [Arg], expected: Option<&Ty>) -> Ty {
        let name = qname(q);
        let builtin = q.member.is_none() && BUILTINS.contains(&name.as_str());
        let callee = if builtin { None } else { self.model.functions.get(&name).cloned() };
        if !builtin && callee.is_none() {
            // Point at the callee itself; a qualified name may contain trivia, so it keeps the call.
            let span = if q.member.is_none() { head(&e.span, name.len()) } else { e.span.clone() };
            self.report("E_UNKNOWN_NAME", &span, format!("Unknown function {name}"), json!({"name": name}));
            self.failed_call_args(args);
            return Ty::Error;
        }
        let modes: Vec<Mode> = match &callee {
            Some(c) => c.params.iter().map(|(m, _)| *m).collect(),
            // `println(in t)` borrows a String; `println(s)` takes a literal.
            None if name == zorn_ir::PRINTLN && args.len() == 1 && args[0].mode == Mode::In => vec![Mode::In],
            None => builtin_modes(&name).to_vec(),
        };
        if modes.len() != args.len() {
            let noun = if modes.len() == 1 { "argument" } else { "arguments" };
            self.report("E_ARG_COUNT", &e.span, format!("{name} takes {} {noun}, found {}", modes.len(), args.len()),
                json!({"function": name, "expected": modes.len(), "found": args.len()}));
            self.failed_call_args(args);
            return callee.map_or(Ty::Error, |c| c.ret);
        }
        let starts: Vec<Span> = args.iter().enumerate().map(|(i, a)| e.part(i).cloned().unwrap_or_else(|| a.value.span.clone())).collect();
        let mut modes_ok = vec![true; args.len()];
        for (i, (arg, &mode)) in args.iter().zip(&modes).enumerate() {
            let ok = match mode { Mode::Value | Mode::Move => arg.mode == Mode::Value, m => arg.mode == m };
            if !ok {
                modes_ok[i] = false;
                self.mode_mismatch(&name, i, arg, mode, &starts[i]);
            }
        }
        let (mark_inout, mark_move) = (self.inouts.len(), self.moves.len());
        let mut borrowed: Vec<(usize, Path, Mode)> = Vec::new();
        let mut tys = vec![Ty::Error; args.len()];
        let order: Vec<usize> = if builtin && name.starts_with("wrapping_") && flexible(&args[0].value) && !flexible(&args[1].value) {
            vec![1, 0]
        } else {
            (0..args.len()).collect()
        };
        for &i in &order {
            let arg = &args[i];
            let wanted = match &callee {
                Some(c) => Some(c.params[i].1.clone()),
                None if name == zorn_ir::PRINTLN && modes[i] == Mode::In => Some(Ty::String),
                None => builtin_expected(&name, i, &tys, expected),
            };
            let mode = modes[i];
            tys[i] = match mode {
                Mode::Value if builtin && wanted == Some(Ty::Str) => {
                    self.in_str = true;
                    self.value(&arg.value, wanted.as_ref(), STORE)
                }
                Mode::Value | Mode::Move => self.value(&arg.value, wanted.as_ref(), STORE),
                _ if is_place(&arg.value) && !self.is_extent(&arg.value) => {
                    let p = self.place(&arg.value, Access::Deferred);
                    if let Some(path) = p.path {
                        let moved_here = self.moves[mark_move..].iter().any(|(id, _)| *id == path.root);
                        if !moved_here && let Some(root) = root_name(&arg.value) { self.check_live(path.root, root); }
                        if mode == Mode::InOut && modes_ok[i] { self.check_mutable(&path, &starts[i]); }
                        borrowed.push((i, path, mode));
                    }
                    p.ty
                }
                Mode::In => {
                    self.in_str = wanted == Some(Ty::Str);
                    // Even a literal needs an addressable slot for a non-place borrow.
                    let ty = self.value(&arg.value, wanted.as_ref(), STORE);
                    self.temp(&ty);
                    self.in_str = false;
                    ty
                }
                _ => {
                    if modes_ok[i] {
                        self.report("E_MUTATE_IN", &starts[i], "An inout argument must be a mutable place, not a temporary",
                            json!({"function": name, "argument": i}));
                    }
                    self.value(&arg.value, wanted.as_ref(), OPERAND)
                }
            };
            if let Some(wanted) = &wanted { self.check(&arg.value, &tys[i], wanted); }
        }
        let ret = match callee {
            Some(c) => c.ret,
            None => self.builtin_result(e, &name, args, &tys, expected),
        };
        self.exclusivity(&name, &borrowed, &starts, mark_inout, mark_move);
        for (i, path, mode) in borrowed {
            if mode == Mode::InOut {
                let hoist = self.hoist.filter(|_| self.conditional == 0);
                self.inouts.push(Inout { path, marker: starts[i].clone(), call: e, hoist });
            }
        }
        ret
    }

    /// Checks the arguments of a call that is already reported (unknown callee or wrong count).
    /// Their parameter types are unknown, so a string literal is not blamed on its own: the
    /// call's diagnostic is the cause (DESIGN.md §8.4, one step to recovery).
    fn failed_call_args(&mut self, args: &'a [Arg]) {
        for a in args {
            self.in_str = matches!(a.value.kind, ExprKind::String(_));
            self.value(&a.value, None, OPERAND);
            self.in_str = false;
        }
    }

    fn mode_mismatch(&mut self, name: &str, i: usize, arg: &Arg, mode: Mode, start: &Span) {
        let word = |m: Mode| match m { Mode::In => "in", Mode::InOut => "inout", Mode::Move => "move", Mode::Value => "by-value" };
        let (replacement, span, description) = match (arg.mode, mode) {
            (Mode::Value, m) => (format!("{} ", word(m)), at(&arg.value.span, false), format!("Insert the {} marker", word(m))),
            (_, Mode::Value | Mode::Move) => (String::new(), between(start, &arg.value.span), format!("Remove the {} marker", word(arg.mode))),
            (_, m) => (word(m).to_string(), start.clone(), format!("Use the {} marker", word(m))),
        };
        let d = self.report("E_ARG_MODE_MISMATCH", start, format!("Argument {} of {name} is passed {}, but the parameter is {}", i + 1, word(arg.mode), word(mode)),
            json!({"function": name, "argument": i, "expected": word(mode), "found": word(arg.mode)}));
        d.fixes.push(Fix { span, replacement, description });
    }

    /// §5.3 rule 2 for one call: its borrowed places against each other, against `inout`
    /// borrows of calls nested in its arguments, and against moves during argument evaluation.
    fn exclusivity(&mut self, name: &str, borrowed: &[(usize, Path, Mode)], starts: &[Span], mark_inout: usize, mark_move: usize) {
        for (j, (aj, pj, mj)) in borrowed.iter().enumerate() {
            if let Some((_, pi, _)) = borrowed[..j].iter().find(|(_, pi, mi)| (*mi == Mode::InOut || *mj == Mode::InOut) && overlap(pi, pj))
                && self.reported.insert(starts[*aj].start)
            {
                self.report("E_ALIAS_CONFLICT", &starts[*aj], format!("{} overlaps {} in the same call to {name}", pj.text, pi.text),
                    json!({"function": name, "paths": [pi.text, pj.text]}));
            }
        }
        for k in mark_inout..self.inouts.len() {
            let Some((_, p, _)) = borrowed.iter().find(|(_, p, _)| overlap(p, &self.inouts[k].path)) else { continue };
            if !self.reported.insert(self.inouts[k].marker.start) { continue; }
            let (marker, nested, call, hoist) = (self.inouts[k].marker.clone(), self.inouts[k].path.text.clone(), self.inouts[k].call, self.inouts[k].hoist);
            let text = p.text.clone();
            let fixes = self.hoist_fix(call, hoist);
            let d = self.report("E_ALIAS_CONFLICT", &marker, format!("This call mutates {nested} while {name} borrows {text}"),
                json!({"function": name, "paths": [text, nested]}));
            d.fixes = fixes;
        }
        for k in mark_move..self.moves.len() {
            let (id, span) = self.moves[k].clone();
            let Some((_, p, _)) = borrowed.iter().find(|(_, p, _)| p.root == id) else { continue };
            if !self.reported.insert(span.start) { continue; }
            let moved = self.bindings[id].name.clone();
            let text = p.text.clone();
            self.report("E_ALIAS_CONFLICT", &span, format!("{moved} is moved while {name} borrows {text}"),
                json!({"function": name, "paths": [text, moved]}));
        }
    }

    fn hoist_fix(&self, call: &Expr, hoist: Option<&Stmt>) -> Vec<Fix> {
        let Some(stmt) = hoist else { return Vec::new() };
        let ExprKind::Call(q, _) = &call.kind else { return Vec::new() };
        let base = format!("{}_result", qname(q).replace('.', "_"));
        let name = (1..).map(|n| if n == 1 { base.clone() } else { format!("{base}{n}") })
            .find(|n| !self.names.contains(n)).unwrap_or(base);
        let owned = self.slot_of.get(&(call as *const Expr as usize)).and_then(|&s| self.slots[s].as_ref())
            .and_then(|t| self.types.get(t)).is_some_and(|t| !t.copy);
        let indent = " ".repeat(stmt.span.col.saturating_sub(1));
        let description = format!("Hoist the nested call into let {name} before the statement");
        vec![
            Fix { span: at(&stmt.span, false), replacement: format!("let {name} = {};\n{indent}", fmt_expr(call)), description: description.clone() },
            Fix { span: call.span.clone(), replacement: if owned { format!("move {name}") } else { name }, description },
        ]
    }

    fn builtin_result(&mut self, e: &Expr, name: &str, args: &[Arg], tys: &[Ty], expected: Option<&Ty>) -> Ty {
        let need = |b: &mut Self, i: usize, wanted: &str| {
            if !tys[i].is_error() {
                b.report("E_TYPE_MISMATCH", &args[i].value.span, format!("{name} needs {wanted}, found {}", tys[i].spelling()),
                    json!({"expected": wanted, "found": tys[i].spelling()}));
            }
            Ty::Error
        };
        match name {
            "arena_new" | "seq_new" => match expected {
                Some(t @ Ty::Arena(_)) if name == "arena_new" => t.clone(),
                Some(t @ Ty::Seq(_)) if name == "seq_new" => t.clone(),
                Some(t) if t.is_error() => Ty::Error,
                Some(t) => {
                    let (what, found) = if name == "arena_new" { ("an arena", "Arena<_>") } else { ("a sequence", "Seq<_>") };
                    self.report("E_TYPE_MISMATCH", &e.span, format!("Expected {}, found {what}", t.spelling()),
                        json!({"expected": t.spelling(), "found": found}));
                    Ty::Error
                }
                None => {
                    self.report("E_TYPE_ANNOTATION_NEEDED", &e.span, format!("The element type of {name}() is not known here"),
                        json!({"expression": format!("{name}()")}));
                    Ty::Error
                }
            },
            "arena_alloc" | "arena_free" | "arena_contains" | "arena_get" | "arena_len" => match &tys[0] {
                Ty::Arena(t) => match name {
                    "arena_alloc" => self.inferred(Ty::Handle(t.clone()), &e.span),
                    "arena_get" => self.inferred(Ty::Option(t.clone()), &e.span),
                    "arena_len" => Ty::USIZE,
                    _ => Ty::BOOL,
                },
                _ => need(self, 0, "an arena"),
            },
            "seq_push" | "seq_len" | "seq_get" | "seq_remove" => match &tys[0] {
                Ty::Seq(t) if !t.is_error() => match name {
                    "seq_push" => Ty::Void,
                    "seq_len" => Ty::USIZE,
                    "seq_get" if !self.is_copy(t) => {
                        self.report("E_PARTIAL_MOVE", &e.span,
                            format!("seq_get cannot copy an owned {} element; use seq_remove to transfer it", t.spelling()),
                            json!({"place": fmt_expr(&args[0].value), "type": t.spelling()}));
                        Ty::Error
                    }
                    _ => (**t).clone(),
                },
                _ => need(self, 0, "a sequence"),
            },
            "bytes_new" => self.inferred(Ty::Bytes, &e.span),
            "arg_count" => Ty::USIZE,
            "arg" => self.inferred(Ty::Bytes, &e.span),
            "exit" => {
                if !self.main {
                    self.report("E_EXIT_OUTSIDE_MAIN", &head(&e.span, name.len()),
                        "exit can only end the main block; return a status to the main block instead",
                        json!({"function": name}));
                }
                Ty::Void
            }
            "bytes_push" | "bytes_len" | "bytes_get" | "bytes_set" | "bytes_clear" => match &tys[0] {
                Ty::Bytes => match name {
                    "bytes_len" => Ty::USIZE,
                    "bytes_get" => Ty::Prim(Primitive::U8),
                    _ => Ty::Void,
                },
                _ => need(self, 0, "a Bytes buffer"),
            },
            "string_new" | "string_from" => self.inferred(Ty::String, &e.span),
            n if n.starts_with("string_") => match &tys[0] {
                Ty::String => match n {
                    "string_len" | "string_char_count" | "string_next" | "string_push_utf8_lossy" => Ty::USIZE,
                    "string_byte" => Ty::Prim(Primitive::U8),
                    "string_char_at" => Ty::U32,
                    "string_eq" | "string_push_utf8" => Ty::BOOL,
                    "string_cmp" => Ty::Prim(Primitive::I32),
                    "string_slice" => self.inferred(Ty::String, &e.span),
                    "string_to_bytes" => self.inferred(Ty::Bytes, &e.span),
                    "string_find" => self.inferred(Ty::Option(Box::new(Ty::USIZE)), &e.span),
                    _ => Ty::Void,
                },
                _ => need(self, 0, "a String"),
            },
            "is_some" | "is_none" => match &tys[0] { Ty::Option(_) => Ty::BOOL, _ => need(self, 0, "an Option") },
            "unwrap" | "unwrap_or" => match &tys[0] { Ty::Option(t) => (**t).clone(), _ => need(self, 0, "an Option") },
            "swap" | "println" => Ty::Void,
            _ => {
                let i = usize::from(flexible(&args[0].value) && !flexible(&args[1].value));
                if tys[i].is_int() || tys[i].is_error() { tys[i].clone() } else { need(self, i, "an integer type") }
            }
        }
    }
}

fn builtin_expected(name: &str, i: usize, tys: &[Ty], expected: Option<&Ty>) -> Option<Ty> {
    let elem = |t: &Ty| if let Ty::Arena(t) | Ty::Option(t) = t { Some((**t).clone()) } else { None };
    match (name, i) {
        ("arena_alloc", 1) => elem(&tys[0]),
        ("arena_free" | "arena_contains" | "arena_get", 1) => elem(&tys[0]).map(|t| Ty::Handle(Box::new(t))),
        ("unwrap" | "unwrap_or", 0) => expected.map(|t| Ty::Option(Box::new(t.clone()))),
        ("unwrap_or", 1) => elem(&tys[0]).or_else(|| expected.cloned()),
        ("swap", 1) => Some(tys[0].clone()).filter(|t| !t.is_error()),
        ("bytes_push", 1) | ("bytes_set", 2) => Some(Ty::Prim(Primitive::U8)),
        ("bytes_get" | "bytes_set", 1) => Some(Ty::USIZE),
        ("seq_push", 1) => if let Ty::Seq(t) = &tys[0] { Some((**t).clone()) } else { None },
        ("seq_get" | "seq_remove", 1) => Some(Ty::USIZE),
        ("println", 0) => Some(Ty::Str),
        ("arg", 0) => Some(Ty::USIZE),
        ("exit", 0) => Some(Ty::Prim(Primitive::U8)),
        ("string_from", 0) | ("string_push_str", 1) => Some(Ty::Str),
        ("string_byte" | "string_char_at" | "string_next" | "string_slice", 1) | ("string_slice" | "string_find", 2) => Some(Ty::USIZE),
        ("string_push_char", 1) => Some(Ty::U32),
        ("string_append" | "string_find" | "string_eq" | "string_cmp", 1) => Some(Ty::String),
        ("string_push_utf8" | "string_push_utf8_lossy", 1) => Some(Ty::Bytes),
        (n, _) if n.starts_with("wrapping_") => Some(tys[1 - i].clone()).filter(|t| !t.is_error()).or_else(|| expected.cloned()),
        _ => None,
    }
}

/// The read-only extent projection of a fixed-array place (§10.3).
const EXTENT: &str = "len";

fn is_place(e: &Expr) -> bool {
    match &e.kind { ExprKind::Name(_) => true, ExprKind::Field(b, _) | ExprKind::Index(b, _) => is_place(b), _ => false }
}

fn root_name(e: &Expr) -> Option<&Expr> {
    match &e.kind { ExprKind::Name(_) => Some(e), ExprKind::Field(b, _) | ExprKind::Index(b, _) => root_name(b), _ => None }
}

/// An unsuffixed literal expression whose type comes from its context.
fn flexible(e: &Expr) -> bool {
    match &e.kind {
        ExprKind::Integer(l) => l.suffix.is_none(),
        ExprKind::Float(l) => l.suffix.is_none(),
        ExprKind::Unary(UnaryOp::Neg | UnaryOp::BitNot, inner) => flexible(inner),
        ExprKind::Binary(op, l, r) => !matches!(op, BinaryOp::Shl | BinaryOp::Shr | BinaryOp::And | BinaryOp::Or)
            && !matches!(op, BinaryOp::Eq | BinaryOp::Ne | BinaryOp::Lt | BinaryOp::Le | BinaryOp::Gt | BinaryOp::Ge)
            && flexible(l) && flexible(r),
        _ => false,
    }
}

fn needs_temp(e: &Expr) -> bool {
    !matches!(e.kind, ExprKind::Integer(_) | ExprKind::Float(_) | ExprKind::String(_) | ExprKind::Bool(_)
        | ExprKind::Variant(..) | ExprKind::Name(_) | ExprKind::Field(..) | ExprKind::Index(..))
}

/// The operand types an arithmetic or bitwise operator rejects, if `ty` is one of them.
fn arithmetic(op: BinaryOp, ty: &Ty) -> Option<&'static str> {
    use BinaryOp::*;
    match op {
        Add | Sub | Mul | Div if !ty.is_numeric() => Some("an integer or float type"),
        Rem | BitAnd | BitOr | BitXor if !ty.is_int() => Some("an integer type"),
        _ => None,
    }
}

fn op_text(op: BinaryOp) -> &'static str {
    use BinaryOp::*;
    match op {
        Or => "||", And => "&&", Eq => "==", Ne => "!=", Lt => "<", Le => "<=", Gt => ">", Ge => ">=",
        BitOr => "|", BitXor => "^", BitAnd => "&", Shl => "<<", Shr => ">>",
        Add => "+", Sub => "-", Mul => "*", Div => "/", Rem => "%",
    }
}

/// An empty span at the start or end of `span`.
pub(crate) fn at(span: &Span, end: bool) -> Span {
    if end {
        Span { start: span.end, line: span.end_line, col: span.end_col, ..span.clone() }
    } else {
        Span { end: span.start, end_line: span.line, end_col: span.col, ..span.clone() }
    }
}

/// From the start of `from` to the start of `to`.
fn between(from: &Span, to: &Span) -> Span {
    Span { end: to.start, end_line: to.line, end_col: to.col, ..from.clone() }
}

/// The `Name::V` part of an arm's variant pattern.
fn arm_pattern(arm: &zorn_syntax::MatchArm, n: &NamedType, v: &str) -> Span {
    offset(&arm.span, 0, n.name.len() + n.hash.as_ref().map_or(0, |h| h.len() + 1) + 2 + v.len())
}

/// `len` ASCII characters starting `chars` after the start of a single-line token sequence.
fn offset(span: &Span, chars: usize, len: usize) -> Span {
    Span { start: span.start + chars, end: span.start + chars + len, col: span.col + chars, end_line: span.line,
        end_col: span.col + chars + len, ..span.clone() }
}

/// The first `len` ASCII characters of a span, such as the callee name of a call.
pub(crate) fn head(span: &Span, len: usize) -> Span {
    Span { end: span.start + len, end_line: span.line, end_col: span.col + len, ..span.clone() }
}

/// The last `len` ASCII characters of a span, such as the field name of a projection.
pub(crate) fn tail(span: &Span, len: usize) -> Span {
    Span { start: span.end.saturating_sub(len), line: span.end_line, col: span.end_col.saturating_sub(len), ..span.clone() }
}

/// Every name bound anywhere in a body, so a hoisted `let` can pick a fresh one.
fn collect_names(b: &Block, names: &mut BTreeSet<String>) {
    for s in &b.kind {
        match &s.kind {
            StmtKind::Let { name, .. } => { names.insert(name.clone()); }
            StmtKind::If { then, otherwise, .. } => {
                collect_names(then, names);
                let mut next = otherwise.as_ref();
                while let Some(e) = next {
                    match e {
                        Else::Block(b) => { collect_names(b, names); next = None; }
                        Else::If(s) => match &s.kind {
                            StmtKind::If { then, otherwise, .. } => { collect_names(then, names); next = otherwise.as_ref(); }
                            _ => next = None,
                        },
                    }
                }
            }
            StmtKind::While { body, .. } => collect_names(body, names),
            StmtKind::For { name, body, .. } => { names.insert(name.clone()); collect_names(body, names); }
            StmtKind::Match { arms, .. } => for arm in &arms.kind {
                if let Pattern::Some(n) | Pattern::VariantPayload(_, _, Some(n)) = &arm.kind.0 { names.insert(n.clone()); }
                collect_names(&arm.kind.1, names);
            },
            _ => {}
        }
    }
}

/// Whether a type mentions `Name#hash` anywhere.
fn hashed(ty: &Type) -> bool {
    match &ty.kind {
        TypeKind::Named(n) => n.hash.is_some(),
        TypeKind::Array(t, _) | TypeKind::Arena(t) | TypeKind::Seq(t) | TypeKind::Handle(t) | TypeKind::Option(t) => hashed(t),
        _ => false,
    }
}
