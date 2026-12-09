//! Lowering of verified function bodies to C17 in A-normal form (DESIGN.md §4.7, §4.8, §6).
//!
//! Every operand that can trap, call or read state is evaluated into a fresh temporary in source
//! order, so C's unspecified evaluation order is never observable. Integer operations go through
//! the checked helpers of `zorn_rt.h`; comparisons of two operands of the same type are the
//! only C operators applied to integers. Places are resolved in two phases: index expressions are
//! evaluated first (left to right), and the bounds and handle checks run afterwards, immediately
//! before the address is used.

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write;

use zorn_ir::DropPlan;
use zorn_syntax::{
    Arg, AssignOp, BinaryOp, Block, Else, Expr, ExprKind, ForIter, IntegerLiteral, MatchArm, Mode, Pattern, Radix,
    Span, Stmt, StmtKind, Type, UnaryOp,
};

use crate::names;
use crate::types::CTypes;

/// The most iterations a counted loop runs between two safepoint polls (DESIGN.md §7.4). Large
/// enough that the poll is amortized and a constant-length array loop (4096 elements and fewer)
/// runs as one plain loop; small enough that the unpolled work, `STRIP_ITERS` times one loop body
/// without its calls and inner loops (which poll themselves), stays far below a millisecond.
pub const STRIP_ITERS: u32 = 4096;

/// Below this many known iterations, leave byte pushes as a simple short loop.
const MIN_BYTE_FILL_ITERS: i128 = 16;

/// One entry of the descriptor's trap-site table. Its index is the site id passed to every helper
/// that can trap.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrapSite {
    pub func: String,
    pub line: usize,
    pub col: usize,
    pub what: String,
}

/// Bytes of expression text kept in a trap site (ticket tk-b077e4).
pub const WHAT_LIMIT: usize = 120;

/// The C-level signature of a callable: a user function or a platform import.
#[derive(Debug, Clone)]
pub struct Callee {
    pub c_name: String,
    pub params: Vec<(Mode, String)>,
    pub ret: Option<String>,
    /// Slot in `ctx->imports` for platform imports.
    pub import: Option<usize>,
}

/// Program-wide state shared by all function lowerings.
pub struct Program<'a> {
    pub ct: &'a CTypes<'a>,
    /// Canonical source; every span refers to it.
    pub source: &'a str,
    pub slots: HashMap<usize, usize>,
    pub expr_types: &'a [Option<String>],
    pub callees: BTreeMap<String, Callee>,
    pub sites: Vec<TrapSite>,
    pub error: Option<String>,
}

impl<'a> Program<'a> {
    /// The canonical text of a span, on one line and cut to `WHAT_LIMIT` bytes.
    pub fn text(&self, span: &Span) -> String {
        let raw = self.source.get(span.start..span.end).unwrap_or("");
        let mut out = String::with_capacity(raw.len());
        let mut lines = raw.split('\n');
        if let Some(first) = lines.next() { out.push_str(first.trim_end()); }
        for line in lines { out.push(' '); out.push_str(line.trim()); }
        truncate(out, WHAT_LIMIT)
    }

    pub fn site(&mut self, func: &str, span: &Span, what: String) -> u32 {
        self.sites.push(TrapSite { func: func.into(), line: span.line, col: span.col, what: truncate(what, WHAT_LIMIT) });
        (self.sites.len() - 1) as u32
    }

    pub fn drop_helpers(&mut self) -> String {
        let ct = self.ct;
        ct.drop_helpers(|ty| {
            let description = if ct.layout(ty).kind == "seq" { "dropping sequence elements" } else { "dropping array elements" };
            self.site(&format!("destruction of {ty}"), &no_span(), description.into())
        })
    }

    fn fail(&mut self, message: String) {
        if self.error.is_none() { self.error = Some(message); }
    }
}

pub(crate) fn no_span() -> Span {
    Span { file: Default::default(), start: 0, end: 0, line: 0, col: 0, end_line: 0, end_col: 0 }
}

fn truncate(mut s: String, limit: usize) -> String {
    if s.len() > limit {
        let mut end = limit;
        while !s.is_char_boundary(end) { end -= 1; }
        s.truncate(end);
    }
    s
}

/// How a binding is named in C.
#[derive(Debug, Clone)]
struct Binding {
    /// An lvalue: `v_x`, or `(*v_x)` for a parameter passed by pointer.
    lv: String,
    ty: String,
}

enum Proj {
    Field(String),
    Index { idx: String, check: Option<(u32, u32)> },
    Seq { idx: String, elem: String, site: u32 },
    Arena { handle: String, binding: Option<(String, usize)>, elem: String, site: u32 },
}

/// A place whose index expressions have been evaluated but whose checks have not run yet.
struct Plan {
    root: String,
    projs: Vec<Proj>,
    /// Owned temporaries the place was projected from; destroyed after the place is read.
    drops: Vec<(String, String)>,
}

enum ArgVal {
    Value(String),
    Place(Plan, Mode, String),
    /// An `in` argument that is not a place, evaluated into an addressable temporary.
    InTemp(String, String),
    /// The UTF-8 view borrowed by `println(in t)`, with an owned temporary if `t` is not a place.
    View(Plan, Option<String>),
}

/// What a function returns in C.
#[derive(Clone)]
enum Ret {
    Void,
    Scalar,
    /// Aggregates are built in place through the hidden `zorn_ret` pointer.
    Aggregate,
    /// The main block returns its exit status as a `uint8_t`: 0 unless `exit(code)` ends it (§10.6.5).
    Status,
}

/// How a checked `migrate` body reaches the plan's conversions (ticket tk-c935fa): expression slots of
/// `migrate(in …)` and of struct literals with `..old`, mapped to plan entries (`zorn_m_<n>`).
#[derive(Debug, Clone, Default)]
pub struct MigrationLowering {
    pub conversions: BTreeMap<usize, usize>,
    /// The fields a spread fills, in target declaration order, with their conversions.
    pub field_conversions: BTreeMap<usize, Vec<(String, usize)>>,
    /// The C type key of each base-program type named `Name#<hash>` in the body's written types.
    pub old_types: BTreeMap<String, String>,
}

/// Lowers one function-like body. Units and migrations reuse it with their own parameters.
pub struct FnLower<'p, 'a> {
    pub prog: &'p mut Program<'a>,
    /// Function name recorded in trap sites.
    func: String,
    drops: &'p DropPlan,
    out: String,
    indent: usize,
    next_temp: usize,
    next_label: usize,
    scopes: Vec<Vec<(String, Binding)>>,
    /// Break label of each enclosing loop and whether it is used.
    loops: Vec<(String, bool)>,
    ret: Ret,
    migration: Option<&'p MigrationLowering>,
    // Only pointers declared in a dominating C scope can be reused.
    slot_scopes: Vec<HashMap<(String, String), String>>,
    mutation: usize,
    range_bounds: Vec<(String, u32)>,
    carried_read: Option<(usize, String)>,
    /// The first loop/repeat can share the entry poll only when nothing observable precedes it.
    entry_loop: Option<usize>,
    entry_repeat: Option<usize>,
    /// Stable sequence and Bytes headers: (lvalue, borrowed snapshot temporary).
    seq_snaps: Vec<(String, String)>,
    /// Poll sites shared by the proved nest and its original fallback.
    nest_sites: HashMap<usize, u32>,
    /// Receives the helper functions of proved chunks, which the caller places before this
    /// function. Without it a proved chunk runs inline, without `restrict` storage.
    chunks: Option<&'p mut String>,
}

/// A parameter of a lowered body, with its C declaration.
pub struct Param {
    pub mode: Mode,
    pub name: String,
    pub ty: String,
}

impl<'p, 'a> FnLower<'p, 'a> {
    pub fn new(prog: &'p mut Program<'a>, func: &str, drops: &'p DropPlan) -> Self {
        FnLower { prog, func: func.into(), drops, out: String::new(), indent: 1, next_temp: 1, next_label: 1,
            scopes: vec![Vec::new()], loops: Vec::new(), ret: Ret::Void, migration: None,
            slot_scopes: vec![HashMap::new()], mutation: 0, range_bounds: Vec::new(), carried_read: None,
            entry_loop: None, entry_repeat: None, seq_snaps: Vec::new(), nest_sites: HashMap::new(), chunks: None }
    }

    /// Emits each proved chunk as a call of a `static inline` helper appended to `sink` (see
    /// `chunk_helper`). The caller writes `sink` before the function that this lowering returns.
    pub fn outline_chunks(mut self, sink: &'p mut String) -> Self {
        self.chunks = Some(sink);
        self
    }

    /// The body of a user conversion `void zorn_m_<n>(zorn_ctx_t *ctx, const Old *v_<old>, New *zorn_ret)`:
    /// `old` is a read-only view, and the result, aggregate or not, is built through `zorn_ret`.
    pub fn migration_body(mut self, conv: &'p MigrationLowering, binding: &str, old_ty: &str, body: &Block,
        entry_site: u32) -> String
    {
        self.migration = Some(conv);
        self.ret = Ret::Aggregate;
        self.bind(binding, format!("(*{})", names::local(binding)), old_ty);
        self.line(&format!("zorn_stack_check(ctx, {entry_site}u);"));
        self.line(&format!("zorn_safepoint(ctx, {entry_site}u);"));
        self.mark_entry_poll(body);
        self.block_body(body);
        self.out
    }

    fn ct(&self) -> &'a CTypes<'a> { self.prog.ct }

    /// The C parameter list (after `zorn_ctx_t *ctx`) of a function with these parameters and result.
    pub fn c_params(ct: &CTypes, params: &[Param], ret: Option<&str>) -> String {
        let mut out = String::from("zorn_ctx_t *ctx");
        if let Some(r) = ret && ct.is_aggregate(r) { write!(out, ", {} *zorn_ret", ct.c(r)).unwrap(); }
        for p in params { write!(out, ", {}", Self::c_param(ct, p.mode, &p.ty, &names::local(&p.name))).unwrap(); }
        out
    }

    fn c_param(ct: &CTypes, mode: Mode, ty: &str, name: &str) -> String {
        if ty == "str" { return format!("zorn_str_t {name}"); }
        let c = ct.c(ty);
        match mode {
            Mode::InOut => format!("{c} *{name}"),
            Mode::In if ct.is_aggregate(ty) => format!("const {c} *{name}"),
            _ => format!("{c} {name}"),
        }
    }

    pub fn c_return(ct: &CTypes, ret: Option<&str>) -> String {
        match ret { Some(r) if !ct.is_aggregate(r) => ct.c(r), _ => "void".into() }
    }

    /// Binds the parameters, emits the entry check and the body. Returns the statements of the body.
    pub fn function(mut self, params: &[Param], ret: Option<&str>, body: &Block, entry_site: u32) -> String {
        let ct = self.ct();
        self.ret = match ret { None => Ret::Void, Some(r) if ct.is_aggregate(r) => Ret::Aggregate, Some(_) => Ret::Scalar };
        for p in params {
            let local = names::local(&p.name);
            let by_pointer = p.mode == Mode::InOut || (p.mode == Mode::In && ct.is_aggregate(&p.ty));
            let lv = if by_pointer { format!("(*{local})") } else { local };
            self.bind(&p.name, lv, &p.ty);
        }
        self.line(&format!("zorn_stack_check(ctx, {entry_site}u);"));
        self.line(&format!("zorn_safepoint(ctx, {entry_site}u);"));
        self.mark_entry_poll(body);
        self.block_body(body);
        if matches!(self.ret, Ret::Scalar) {
            // Unreachable for a verified program (every path returns); keeps C's flow analysis exact.
            self.line(&format!("zorn_trap(ctx, ZORN_TRAP_INVALID_STATE, {entry_site}u);"));
        }
        self.out
    }

    /// The main block (§§10.6.1, 10.6.5): a parameterless body that returns its exit status.
    pub fn main_block(mut self, body: &Block, entry_site: u32) -> String {
        self.ret = Ret::Status;
        self.line(&format!("zorn_stack_check(ctx, {entry_site}u);"));
        self.line(&format!("zorn_safepoint(ctx, {entry_site}u);"));
        self.mark_entry_poll(body);
        self.block_body(body);
        self.line("return 0;");
        self.out
    }

    /// Lowers a `bool` expression with `state` (or other names) bound, for invariants and units.
    pub fn bind_extra(&mut self, name: &str, lv: String, ty: &str) { self.bind(name, lv, ty); }

    /// Evaluates a condition and returns the C name of its value.
    pub fn condition(&mut self, e: &Expr) -> String { self.value(e, false) }

    pub fn emit(&mut self, line: &str) { self.line(line); }

    /// Opens a C block with its own binding scope.
    pub fn open_block(&mut self) { self.open("{"); self.scopes.push(Vec::new()); }

    pub fn close_block(&mut self) { self.scopes.pop(); self.close("}"); }

    pub fn into_code(self) -> String { self.out }

    /// Only literal/name bounds and the very first literal aggregate member can use the entry
    /// poll: no call, trap, store, or control flow may occur between the two checks.
    fn mark_entry_poll(&mut self, body: &Block) {
        if let Some(first) = body.kind.first() {
            match &first.kind {
                StmtKind::For { iter: ForIter::Range(lo, hi), .. }
                    if entry_bound(lo) && entry_bound(hi) => {
                        self.entry_loop = Some(first as *const Stmt as usize);
                    }
                StmtKind::Let { value, .. } | StmtKind::Return(Some(value)) => {
                    self.entry_repeat = first_literal_repeat(value);
                }
                _ => {}
            }
        }
    }

    // ----- output ------------------------------------------------------------------------------

    fn line(&mut self, s: &str) {
        for _ in 0..self.indent { self.out.push_str("    "); }
        self.out.push_str(s);
        self.out.push('\n');
    }

    fn open(&mut self, s: &str) {
        self.line(s);
        self.indent += 1;
        self.slot_scopes.push(HashMap::new());
    }

    fn close(&mut self, s: &str) {
        self.slot_scopes.pop();
        self.indent -= 1;
        self.line(s);
    }

    fn forget_slots(&mut self) {
        for scope in &mut self.slot_scopes { scope.clear(); }
        // A delayed borrow plan may still hold a handle captured before this mutation.
        self.mutation += 1;
    }

    fn temp(&mut self) -> String {
        let t = names::temp(self.next_temp);
        self.next_temp += 1;
        t
    }

    /// Declares `T t = init;` and returns `t`.
    fn let_temp(&mut self, ty: &str, init: &str) -> String {
        let t = self.temp();
        let c = self.c_ty(ty);
        self.line(&format!("{c} {t} = {init};"));
        t
    }

    /// Declares an uninitialized temporary to be built in place.
    fn decl_temp(&mut self, ty: &str) -> String {
        let t = self.temp();
        let c = self.c_ty(ty);
        self.line(&format!("{c} {t};"));
        t
    }

    fn c_ty(&self, ty: &str) -> String { self.ct().c(ty) }

    fn site(&mut self, span: &Span) -> u32 {
        let what = self.prog.text(span);
        let func = self.func.clone();
        self.prog.site(&func, span, what)
    }

    fn site_what(&mut self, span: &Span, what: String) -> u32 {
        let func = self.func.clone();
        self.prog.site(&func, span, what)
    }

    /// The canonical text of a statement without its final `;`.
    fn stmt_text(&self, s: &Stmt) -> String {
        self.prog.text(&s.span).trim_end_matches(';').trim_end().to_string()
    }

    /// The header of a loop or match: its text up to the byte offset where its body starts.
    fn header(&self, s: &Stmt, body_start: usize) -> String {
        let span = Span { end: body_start.max(s.span.start), ..s.span.clone() };
        self.prog.text(&span).trim_end().to_string()
    }

    // ----- scopes ------------------------------------------------------------------------------

    fn bind(&mut self, name: &str, lv: String, ty: &str) {
        self.scopes.last_mut().expect("scope").push((name.into(), Binding { lv, ty: ty.into() }));
    }

    fn lookup(&mut self, name: &str) -> Binding {
        for scope in self.scopes.iter().rev() {
            if let Some((_, b)) = scope.iter().rev().find(|(n, _)| n == name) { return b.clone(); }
        }
        self.prog.fail(format!("unbound name {name} in {}", self.func));
        Binding { lv: "0".into(), ty: "i64".into() }
    }

    fn try_lookup(&self, name: &str) -> Option<Binding> {
        self.scopes.iter().rev().find_map(|scope| scope.iter().rev().find(|(n, _)| n == name).map(|(_, b)| b.clone()))
    }

    fn ty(&mut self, e: &Expr) -> String {
        let slot = self.prog.slots.get(&(e as *const Expr as usize)).copied();
        match slot.and_then(|s| self.prog.expr_types.get(s).cloned().flatten()) {
            Some(t) => t,
            None => {
                self.prog.fail(format!("expression without a type in {}", self.func));
                "i64".into()
            }
        }
    }

    /// The type key of a written type. In a `migrate` body, `Name#<hash>` names a base-program type by
    /// a possibly abbreviated hash (DESIGN.md §3, §4.9); it is respelled to the key of that type.
    fn written(&mut self, t: &Type) -> String {
        let spelled = zorn_ir::type_name(t);
        let Some(conv) = self.migration else { return spelled };
        let mut unresolved = None;
        let key = crate::migrate::respell(&spelled, |ident, hash| match hash {
            None => ident.into(),
            Some(_) => conv.old_types.get(ident).cloned().unwrap_or_else(|| {
                unresolved.get_or_insert_with(|| ident.to_string());
                ident.into()
            }),
        });
        if let Some(ident) = unresolved {
            self.prog.fail(format!("old type {ident} of {spelled} is unresolved in {}", self.func));
            return "i64".into();
        }
        if key != "str" && names::primitive_c(&key).is_none() && self.ct().try_layout(&key).is_none() {
            self.prog.fail(format!("type {key} of a local in {} has no layout", self.func));
            return "i64".into();
        }
        key
    }

    fn drop_names(&mut self, names: &[String]) {
        for name in names {
            let b = self.lookup(name);
            let stmt = self.ct().drop_stmt(&b.ty, &b.lv);
            self.line(&stmt);
        }
    }

    // ----- statements --------------------------------------------------------------------------

    fn block_body(&mut self, b: &Block) {
        let mut stmts = b.kind.as_slice();
        while let Some((stmt, rest)) = stmts.split_first() {
            if let Some((base, n)) = byte_scan(stmt, rest) {
                let plan = self.plan(base);
                let lv = self.resolve(&plan);
                let snap = self.temp();
                self.line(&format!("const zorn_bytes_t {snap} = {lv};"));
                self.seq_snaps.push((lv, snap));
                self.stmt(stmt);
                for s in &rest[..n] { self.stmt(s); }
                self.seq_snaps.pop();
                stmts = &rest[n..];
            } else {
                self.stmt(stmt);
                stmts = rest;
            }
        }
        if let Some(names) = self.drops.block_exits.get(&b.span.start).cloned() { self.drop_names(&names); }
    }

    fn block(&mut self, b: &Block) {
        self.open("{");
        self.scopes.push(Vec::new());
        self.block_body(b);
        self.scopes.pop();
        self.close("}");
    }

    fn stmt(&mut self, s: &Stmt) {
        match &s.kind {
            StmtKind::Let { name, ty, value, .. } => {
                let ty = match ty { Some(t) => self.written(t), None => self.ty(value) };
                let local = names::local(name);
                if self.ct().is_aggregate(&ty) {
                    let c = self.c_ty(&ty);
                    self.line(&format!("{c} {local};"));
                    self.build(value, &local);
                } else {
                    let v = self.value(value, false);
                    let c = self.c_ty(&ty);
                    self.line(&format!("{c} {local} = {v};"));
                }
                self.bind(name, local, &ty);
            }
            StmtKind::Assign { place, op, value } => self.assign(s, place, *op, value),
            StmtKind::If { cond, then, otherwise } => self.if_stmt(cond, then, otherwise.as_ref()),
            StmtKind::While { cond, body } => {
                let site = self.site_what(&s.span, self.header(s, body.span.start));
                let snaps = self.seq_snaps.len();
                if pure_expr(cond) && body.kind.iter().any(|s| matches!(s.kind, StmtKind::For { .. } | StmtKind::While { .. })) {
                    let mut bases = Vec::new();
                    if self.stable_loop_headers(body, &mut bases) && self.repeated_seq(&bases) {
                        for base in bases {
                            let plan = self.plan(base);
                            let lv = self.resolve(&plan);
                            if !self.seq_snaps.iter().any(|(l, _)| *l == lv) {
                                let t = self.temp();
                                self.line(&format!("const zorn_seq_t {t} = {lv};"));
                                self.seq_snaps.push((lv, t));
                            }
                        }
                    }
                }
                if let Some(shape) = monotone_while(cond, body)
                    && names::int_tag(&self.ty(shape.induction)).is_some()
                    && [shape.induction, shape.bound, shape.stride].into_iter().all(|e| {
                        if let ExprKind::Name(name) = &e.kind { self.lookup(name).lv.starts_with("v_") } else { true }
                    }) {
                    if matches!(shape.relation, BinaryOp::Lt | BinaryOp::Le) {
                        self.ascending_while(cond, body, &shape, site);
                    } else {
                        self.counted_while(cond, body, shape.stride, site);
                    }
                } else {
                    let label = self.loop_open(site);
                    let c = self.value(cond, false);
                    self.line(&format!("if (!{c}) break;"));
                    self.block(body);
                    self.loop_close(label);
                }
                self.seq_snaps.truncate(snaps);
            }
            StmtKind::For { name, iter, body } => self.for_stmt(s, name, iter, body),
            StmtKind::Match { value, arms } => self.match_stmt(s, value, &arms.kind, arms.span.start),
            StmtKind::Return(value) => self.return_stmt(s, value.as_deref()),
            StmtKind::Break => {
                if let Some(names) = self.drops.jumps.get(&s.span.start).cloned() { self.drop_names(&names); }
                match self.loops.last_mut() {
                    Some((label, used)) => { *used = true; let l = label.clone(); self.line(&format!("goto {l};")); }
                    None => self.prog.fail("break outside a loop".into()),
                }
            }
            StmtKind::Continue => {
                if let Some(names) = self.drops.jumps.get(&s.span.start).cloned() { self.drop_names(&names); }
                // A C `continue` is never captured by a `switch`. A `while` loop polls at its top; a
                // counted loop continues without a poll for at most `STRIP_ITERS` iterations.
                self.line("continue;");
            }
            StmtKind::Assert(e) => {
                let c = self.value(e, false);
                let site = self.site_what(&s.span, self.stmt_text(s));
                self.line(&format!("if (!{c}) zorn_trap(ctx, ZORN_TRAP_ASSERT, {site}u);"));
            }
            StmtKind::Call(e) => {
                let ty = self.ty(e);
                if let ExprKind::Call(q, args) = &e.kind && zorn_ir::is_exit(q) {
                    // `exit(code);` ends the main block like `return;`, with that status (§10.6.5).
                    if !matches!(self.ret, Ret::Status) { self.prog.fail("exit outside the main block".into()); return; }
                    let v = self.value(&args[0].value, false);
                    let jumps = self.drops.jumps.get(&s.span.start).cloned().unwrap_or_default();
                    self.drop_names(&jumps);
                    self.line(&format!("return {v};"));
                } else if let ExprKind::Call(q, args) = &e.kind {
                    let result = self.call(e, &zorn_ir::qname(q), args, false, None);
                    if let Some(r) = result && !self.ct().is_copy(&ty) {
                        // A discarded owned result is destroyed at once.
                        let stmt = self.ct().drop_stmt(&ty, &r);
                        self.line(&stmt);
                    }
                }
            }
        }
    }

    fn loop_open(&mut self, site: u32) -> usize {
        // A write later in the body can invalidate a preheader fact on the next iteration.
        self.forget_slots();
        let label = self.next_label;
        self.next_label += 1;
        self.loops.push((format!("zorn_g_brk{label}"), false));
        self.open("for (;;) {");
        // Every back-edge returns here, `continue` included.
        self.line(&format!("zorn_safepoint(ctx, {site}u);"));
        label
    }

    /// An entry poll may cover the first chunk. Only later back-edges visit this loop's poll.
    fn chunk_open(&mut self, site: u32, entry_poll: bool) -> usize {
        if entry_poll { self.line(&format!("goto zorn_g_first{};", self.next_label)); }
        let label = self.loop_open(site);
        if entry_poll { self.line(&format!("zorn_g_first{label}: ;")); }
        label
    }

    /// Opens a strip-mined counted loop over `i` (a temporary of type `ty`) up to the fixed bound
    /// `h` (DESIGN.md §7.4): the outer loop polls once per chunk of at most `STRIP_ITERS`
    /// iterations, and the inner loop updates `i` even on `continue`. `break` leaves both loops
    /// through the break label of the outer one.
    fn strip_open(&mut self, site: u32, ty: &str, tag: &str, i: &str, h: &str, entry_poll: bool,
        chunk: Option<&ChunkBody<'_>>) -> (usize, bool)
    {
        let label = self.chunk_open(site, entry_poll);
        self.line(&format!("if (!({i} < {h})) break;"));
        let e = self.let_temp(ty, &format!("zorn_strip_end_{tag}({i}, {h}, {STRIP_ITERS}u)"));
        if let Some(chunk) = chunk { self.chunk_prologue(chunk, site, i, &e, None); }
        self.open(&format!("for (; {i} < {e}; {i} = zorn_wrapping_add_{tag}({i}, 1)) {{"));
        (label, true)
    }

    /// A descending counted while uses an independent iteration counter: the source's checked
    /// induction update and condition remain in their original order. A non-positive runtime
    /// stride falls back to one iteration per poll, including a zero-stride infinite loop.
    fn counted_while(&mut self, cond: &Expr, body: &Block, stride: &Expr, site: u32) {
        let step = self.value(stride, false);
        let label = self.loop_open(site);
        let i = self.let_temp("u32", "0u");
        let h = self.let_temp("u32", &format!("({step} > 0) ? {STRIP_ITERS}u : 1u"));
        let end = self.let_temp("u32", &format!("zorn_strip_end_u32({i}, {h}, {STRIP_ITERS}u)"));
        self.open("for (;;) {");
        self.line(&format!("if (!({i} < {end})) break;"));
        self.line(&format!("{i} = zorn_wrapping_add_u32({i}, 1u);"));
        let c = self.value(cond, false);
        let target = {
            let (target, used) = self.loops.last_mut().expect("while loop");
            *used = true;
            target.clone()
        };
        self.line(&format!("if (!{c}) goto {target};"));
        self.block(body);
        self.close("}");
        self.loop_close(label);
    }

    /// For `a[cast<usize>(k - offset)] = v`, prove the entire chunk including its last
    /// induction update. A failed guard falls through without touching the array or k.
    fn strided_store(&mut self, body: &Block, name: &str, k: &str, step: &str, end: &str, op: &str, ty: &str) {
        let [store, _update] = body.kind.as_slice() else { return };
        let StmtKind::Assign { place, op: AssignOp::Set, value } = &store.kind else { return };
        let ExprKind::Index(base, idx) = &place.kind else { return };
        let ExprKind::Cast { truncate: false, value: index, .. } = &idx.kind else { return };
        if !names::is_signed(ty) || !field_path(base) || !(scalar_literal(value) || field_path(value)) { return; }
        let (var, offset) = match &index.kind {
            ExprKind::Binary(BinaryOp::Sub, v, n) => (v.as_ref(), const_int(n)),
            _ => (index.as_ref(), Some(0)),
        };
        let Some(offset) = offset.filter(|n| *n >= 0) else { return };
        if !matches!(&var.kind, ExprKind::Name(n) if n == name) { return; }
        let base_ty = self.ty(base);
        let Some(array) = self.ct().try_layout(&base_ty).filter(|a| a.kind == "array") else { return };
        let len = array.count.unwrap();
        let elem = self.ty(place);
        if self.ct().is_aggregate(&elem) { return; }
        let max = names::int_range(ty).unwrap().1;
        let high = offset + i128::from(len) - 1;
        let upper = if high < max { format!("{end} <= {} && ", names::int_const(ty, high).unwrap()) } else { String::new() };
        let max = names::int_const(ty, max).unwrap();
        let offset = names::int_const(ty, offset).unwrap();
        let tag = self.tag(ty);
        self.open(&format!("if ({k} >= {offset} && {upper}{end} <= zorn_wrapping_sub_{tag}({max}, {step})) {{"));
        let base = self.plan(base);
        let lv = self.resolve(&base);
        // A pointer-width cursor avoids re-extending the signed offset at every store.
        let pos = self.let_temp("usize", &format!("zorn_trunc_i64_to_usize({k})"));
        let limit = self.let_temp("usize", &format!("zorn_trunc_i64_to_usize({end})"));
        let pitch = self.let_temp("usize", &format!("zorn_trunc_i64_to_usize({step})"));
        self.open("do {");
        let val = self.value(value, false);
        self.line(&format!("{lv}.e[zorn_wrapping_sub_usize({pos}, {offset})] = {val};"));
        self.line(&format!("{pos} = zorn_wrapping_add_usize({pos}, {pitch});"));
        self.line(&format!("{k} = zorn_trunc_u64_to_{tag}({pos});"));
        self.close(&format!("}} while ({pos} {op} {limit});"));
        self.line("continue;");
        self.close("}");
    }

    /// For an increasing induction variable, bound each chunk by its numeric distance instead of
    /// maintaining a second counter in the hot loop. A positive integer stride advances at least
    /// one value per iteration; an inclusive bound therefore uses K-1 and an exclusive one K.
    /// The slow arm retains every-back-edge polling if the runtime stride is not positive.
    fn ascending_while(&mut self, cond: &Expr, body: &Block, shape: &MonotoneWhile<'_>, site: u32) {
        let step = self.value(shape.stride, false);
        let ExprKind::Name(name) = &shape.induction.kind else { unreachable!() };
        let induction = self.lookup(name).lv;
        let ty = self.ty(shape.induction);
        let tag = self.tag(&ty);
        self.open(&format!("if ({step} > 0) {{"));
        let label = self.loop_open(site);
        let c = self.value(cond, false);
        self.line(&format!("if (!{c}) break;"));
        let bound = self.value(shape.bound, false);
        let inclusive = shape.relation == BinaryOp::Le;
        let distance = if inclusive { STRIP_ITERS - 1 } else { STRIP_ITERS };
        let end = self.let_temp(&ty, &format!("zorn_strip_end_{tag}({induction}, {bound}, {distance}u)"));
        let op = if inclusive { "<=" } else { "<" };
        self.strided_store(body, name, &induction, &step, &end, op, &ty);
        self.open("for (;;) {");
        self.line(&format!("if (!({induction} {op} {end})) break;"));
        self.block(body);
        self.close("}");
        self.loop_close(label);
        self.slot_scopes.last_mut().unwrap().clear();
        self.indent -= 1;
        self.line("} else {");
        self.indent += 1;
        let label = self.loop_open(site);
        let c = self.value(cond, false);
        self.line(&format!("if (!{c}) break;"));
        self.block(body);
        self.loop_close(label);
        self.close("}");
    }

    /// Opens a counted loop whose constant trip count is at most `STRIP_ITERS`: one poll before
    /// the loop and none on its back-edge (DESIGN.md §7.4). An enclosing loop therefore still
    /// polls at least once per iteration of its own.
    fn short_open(&mut self, site: u32, tag: &str, i: &str, h: &str, entry_poll: bool,
        chunk: Option<&ChunkBody<'_>>, seed: Option<&str>) -> (usize, bool)
    {
        // As in `loop_open`: a write later in the body can invalidate a preheader fact.
        self.forget_slots();
        if entry_poll {
            self.line("/* zorn_entry_safepoint_for_counted_loop */");
        } else {
            self.line(&format!("zorn_safepoint(ctx, {site}u);"));
        }
        if let Some(chunk) = chunk { self.chunk_prologue(chunk, site, i, h, None); }
        if let Some(seed) = seed { self.line(seed); }
        let label = self.next_label;
        self.next_label += 1;
        self.loops.push((format!("zorn_g_brk{label}"), false));
        // GCC 16 miscompiles nested loops when the update is at the start of the body.
        self.open(&format!("for (; {i} < {h}; {i} = zorn_wrapping_add_{tag}({i}, 1)) {{"));
        (label, false)
    }

    /// Closes a loop opened by `strip_open` (two C loops) or `short_open` (one). `break` always
    /// names the label of the whole loop.
    fn counted_close(&mut self, (label, chunked): (usize, bool)) {
        if chunked { self.close("}"); }
        self.loop_close(label);
    }

    fn loop_close(&mut self, _label: usize) {
        self.close("}");
        let (label, used) = self.loops.pop().expect("loop");
        if used { self.line(&format!("{label}: ;")); }
    }

    fn if_stmt(&mut self, cond: &Expr, then: &Block, otherwise: Option<&Else>) {
        let c = self.value(cond, false);
        self.open(&format!("if ({c}) {{"));
        self.scopes.push(Vec::new());
        self.block_body(then);
        self.scopes.pop();
        match otherwise {
            None => self.close("}"),
            Some(e) => {
                self.slot_scopes.last_mut().unwrap().clear();
                self.indent -= 1;
                self.line("} else {");
                self.indent += 1;
                match e {
                    Else::Block(b) => {
                        self.scopes.push(Vec::new());
                        self.block_body(b);
                        self.scopes.pop();
                    }
                    Else::If(s) => self.stmt(s),
                }
                self.close("}");
            }
        }
    }

    fn for_stmt(&mut self, s: &Stmt, name: &str, iter: &ForIter, body: &Block) {
        let entry_poll = self.entry_loop.take() == Some(s as *const Stmt as usize);
        let nested_site = self.nest_sites.remove(&s.span.start);
        let site = nested_site.unwrap_or_else(|| self.site_what(&s.span, self.header(s, body.span.start)));
        self.open("{");
        match iter {
            ForIter::Range(lo, hi) => {
                let ty = self.ty(lo);
                let tag = names::int_tag(&ty).unwrap_or("i64");
                let l = self.value(lo, true);
                let h = self.value(hi, true);
                let i = self.let_temp(&ty, &l);
                // `hi` is evaluated once (DESIGN.md §4.7), even if the body changes its place.
                let h = self.let_temp(&ty, &h);
                let count = match (const_int(lo), const_int(hi)) {
                    (Some(a), Some(b)) => Some(b - a),
                    _ => None,
                };
                let short = count.is_some_and(|n| n <= i128::from(STRIP_ITERS));
                let fill = !short || count.is_some_and(|n| n >= MIN_BYTE_FILL_ITERS);
                if fill && (short || ty == "usize") && let Some((call, target, byte)) = byte_fill(body) {
                    let (label, begin, end) = if short {
                        // The whole constant range fits in one chunk and polls exactly once, or shares
                        // the entry poll like `short_open`.
                        // Normalize its known length so signed or non-usize bounds need no cast.
                        self.forget_slots();
                        if entry_poll {
                            self.line("/* zorn_entry_safepoint_for_counted_loop */");
                        } else {
                            self.line(&format!("zorn_safepoint(ctx, {site}u);"));
                        }
                        (None, "0u".to_string(), format!("{}u", count.unwrap()))
                    } else {
                        let label = self.chunk_open(site, entry_poll);
                        self.line(&format!("if (!({i} < {h})) break;"));
                        let end = self.let_temp("usize", &format!("zorn_strip_end_usize({i}, {h}, {STRIP_ITERS}u)"));
                        (Some(label), i.clone(), end)
                    };
                    let lv = self.lookup(target).lv;
                    let value = self.value(byte, false);
                    let fill_site = self.site(&call.span);
                    self.line(&format!("zorn_bytes_fill_chunk(ctx, &({lv}), {value}, {begin}, {end}, {fill_site}u);"));
                    self.forget_slots();
                    if let Some(label) = label {
                        self.line(&format!("{i} = {end};"));
                        self.loop_close(label);
                    }
                } else if ty == "usize" && const_int(hi).is_none() && self.extent(hi).is_none()
                    && let [store] = body.kind.as_slice()
                    && let StmtKind::Assign { place, op: AssignOp::Set, value } = &store.kind
                    && let ExprKind::Index(base, idx) = &place.kind
                    && matches!(&idx.kind, ExprKind::Name(n) if n == name)
                    && field_path(base) && scalar_literal(value)
                    && let base_ty = self.ty(base)
                    && let Some(len) = self.ct().try_layout(&base_ty).filter(|a| a.kind == "array").and_then(|a| a.count)
                {
                    let label = self.chunk_open(site, entry_poll);
                    self.line(&format!("if ({i} >= {h}) break;"));
                    let end = self.let_temp("usize", &format!("zorn_strip_end_usize({i}, {h}, {STRIP_ITERS}u)"));
                    let valid = self.let_temp("usize", &format!("{end} < {len}u ? {end} : {len}u"));
                    let plan = self.plan(base);
                    let lv = self.resolve(&plan);
                    let v = self.value(value, false);
                    self.open(&format!("for (; {i} < {valid}; {i} = zorn_wrapping_add_usize({i}, 1u)) {{"));
                    self.line(&format!("{lv}.e[{i}] = {v};"));
                    self.close("}");
                    // Report the first bad index after the valid prefix, not at chunk entry.
                    let at = self.site(&place.span);
                    self.line(&format!("if ({i} < {end}) zorn_trap(ctx, ZORN_TRAP_INDEX_OOB, {at}u);"));
                    self.loop_close(label);
                } else {
                    let mut chunk = self.chunk_body(name, &ty, body);
                    let nest = (nested_site.is_none() && self.chunks.is_some() && ty == "usize")
                        .then(|| self.nest_body(name, body).or_else(|| {
                            if !short && chunk.as_ref().is_some_and(|c| self.repeated_seq(&c.seqs)) { chunk.take() } else { None }
                        })).flatten();
                    if let Some(nest) = &nest {
                        let snaps = self.seq_snaps.len();
                        for axis in &nest.inner {
                            let id = self.site_what(&axis.stmt.span, self.header(axis.stmt, axis.body.span.start));
                            self.nest_sites.insert(axis.stmt.span.start, id);
                        }
                        self.chunk_prologue(nest, site, &i, &h, Some((short, entry_poll)));
                        self.seq_snaps.truncate(snaps);
                    }
                    let snaps = self.seq_snaps.len();
                    let carry = if short && ty == "usize" {
                        self.array_carry(name, lo, hi, body, &i)
                    } else { None };
                    let label = if short { self.short_open(site, tag, &i, &h, entry_poll, chunk.as_ref(), carry.as_ref().map(|c| c.seed.as_str())) }
                        else { self.strip_open(site, &ty, tag, &i, &h, entry_poll, chunk.as_ref()) };
                    let c = self.c_ty(&ty);
                    self.line(&format!("{c} {} = {i};", names::local(name)));
                    self.scopes.push(Vec::new());
                    self.bind(name, names::local(name), &ty);
                    // An extent bound is the constant count of its array (§10.3).
                    let upper = if ty != "usize" { None } else if let ExprKind::Integer(lit) = &hi.kind {
                        integer_value(lit).and_then(|n| u32::try_from(n).ok())
                    } else { self.extent(hi) };
                    if let Some(n) = upper { self.range_bounds.push((name.into(), n)); }
                    if let Some(c) = &carry { self.carried_read = Some((c.read, c.temp.clone())); }
                    self.block(body);
                    if let Some(c) = carry {
                        self.carried_read = None;
                        self.line(&c.update);
                    }
                    if upper.is_some() { self.range_bounds.pop(); }
                    self.scopes.pop();
                    self.counted_close(label);
                    self.seq_snaps.truncate(snaps);
                    if nest.is_some() { self.line(&format!("zorn_g_nest_done{site}: ;")); }
                }
            }
            ForIter::Handles(place) => {
                let plan = self.plan(place);
                let lv = self.resolve(&plan);
                let relocatable = plan.projs.iter().any(|p| matches!(p, Proj::Seq { .. }));
                let a = self.temp();
                let n = if relocatable {
                    self.let_temp("u32", &format!("({lv}).high"))
                } else {
                    self.line(&format!("const zorn_arena_t *{a} = &({lv});"));
                    self.let_temp("u32", &format!("{a}->high"))
                };
                let i = self.let_temp("u32", "0u");
                let label = self.strip_open(site, "u32", "u32", &i, &n, false, None);
                // A sequence containing the arena may move between iterations. Retain the
                // evaluated indices and watermark, then resolve the current element at each visit.
                if relocatable {
                    let lv = self.resolve(&plan);
                    self.line(&format!("const zorn_arena_t *{a} = &({lv});"));
                }
                // The slot bound is fixed at the start; each slot is tested when reached. The
                // generation array has `high` entries, so the read is in bounds.
                let g = self.let_temp("u32", &format!("{i} < {a}->high ? {a}->gens[{i}] : 0u"));
                let h = names::local(name);
                self.line(&format!("zorn_handle_t {h} = {{{i}, {g}}};"));
                self.open(&format!("if (zorn_and_u32({g}, 1u) != 0u) {{"));
                let elem = self.ct().elem(&self.ty(place));
                let ty = format!("Handle<{elem}>");
                let ptr = self.temp();
                let c = self.c_ty(elem);
                self.line(&format!("{c} *{ptr} = zorn_arena_slot({a}, {h}.index);"));
                self.slot_scopes.last_mut().unwrap().insert((lv, name.into()), ptr);
                self.scopes.push(Vec::new());
                self.bind(name, h, &ty);
                self.scopes.push(Vec::new());
                self.block_body(body);
                self.scopes.pop();
                self.scopes.pop();
                self.close("}");
                self.counted_close(label);
            }
        }
        self.close("}");
    }

    // ----- chunks of pure counted loops ----------------------------------------------------------

    /// Do not version a single-axis copy just to test each header once.
    fn repeated_seq(&self, bases: &[&Expr]) -> bool {
        let mut seen = std::collections::HashSet::new();
        bases.iter().any(|e| self.prog.source.get(e.span.start..e.span.end).is_some_and(|p| !seen.insert(p)))
    }

    /// With unsigned addends, a sum that fits below len proves every partial sum too.
    /// Compare against remaining capacity from right to left, so an invariant suffix
    /// can be priced once outside a loop over its leading offset.
    fn sum_bounds(&mut self, chunk: &ChunkBody<'_>, storage: &HashMap<usize, usize>, stores: &[Store],
        last: &str, ok: &str) -> bool
    {
        let mut covered = Vec::new();
        let mut bounds: Vec<(usize, Vec<String>)> = Vec::new();
        for a in &chunk.fast {
            let k = storage[&(a.index as *const Expr as usize)];
            let mut terms = Vec::new();
            if !self.sum_terms(a.idx, &a.lets, &chunk.name, last, &mut terms, &mut covered) { return false; }
            if bounds.iter().any(|(s, t)| *s == k && t.starts_with(&terms)) { continue; }
            bounds.retain(|(s, t)| *s != k || !terms.starts_with(t));
            bounds.push((k, terms));
        }
        if chunk.lets.iter().any(|(v, _)| !covered.contains(&(*v as *const Expr))) { return false; }
        while let Some((k, terms)) = bounds.pop() {
            let mut limit = self.let_temp("usize", &format!("{}.len", stores[k].snap));
            bounds.retain(|(s, other)| {
                if other != &terms { return true; }
                let len = format!("{}.len", stores[*s].snap);
                self.line(&format!("if ({len} < {limit}) {limit} = {len};"));
                false
            });
            for (j, t) in terms.iter().enumerate().rev() {
                self.line(&format!("{ok} = {ok} && {t} < {limit};"));
                if j != 0 { limit = self.let_temp("usize", &format!("zorn_wrapping_sub_usize({limit}, {t})")); }
            }
        }
        true
    }

    fn sum_terms(&self, e: &Expr, lets: &[ScopedLet<'_>], axis: &str, last: &str, terms: &mut Vec<String>,
        covered: &mut Vec<*const Expr>) -> bool
    {
        // Bound expansion of shared let trees. Larger trees keep the memoized endpoint proof.
        if terms.len() >= 16 { return false; }
        match &e.kind {
            ExprKind::Binary(BinaryOp::Add, l, r) =>
                self.sum_terms(l, lets, axis, last, terms, covered) && self.sum_terms(r, lets, axis, last, terms, covered),
            ExprKind::Name(n) if n == axis => { terms.push(last.to_owned()); true }
            ExprKind::Name(n) if let Some(k) = lets.iter().rposition(|(name, _, _)| name == n) => {
                let value = lets[k].1;
                covered.push(value);
                self.sum_terms(value, &lets[..k], axis, last, terms, covered)
            }
            ExprKind::Name(n) => self.try_lookup(n).is_some_and(|b| { terms.push(b.lv); true }),
            ExprKind::Integer(lit) => integer_value(lit).and_then(|v| names::int_const("usize", v))
                .is_some_and(|v| { terms.push(v); true }),
            _ => false,
        }
    }

    /// A short loop ending in the only store `a[i] = ...` can forward it to a read of
    /// `a[i-1]` next iteration. No calls, other stores, control transfers or intervening poll.
    fn array_carry(&mut self, var: &str, lo: &Expr, hi: &Expr, body: &Block, i: &str) -> Option<ArrayCarry> {
        let (last, prefix) = body.kind.split_last()?;
        let StmtKind::Assign { place, op: AssignOp::Set, .. } = &last.kind else { return None };
        let ExprKind::Index(base, index) = &place.kind else { return None };
        if !matches!(&index.kind, ExprKind::Name(n) if n == var) || !field_path(base) { return None; }
        let ty = self.ty(base);
        let layout = self.ct().try_layout(&ty)?;
        let (lo, hi) = (const_int(lo)?, const_int(hi)?);
        if layout.kind != "array" || lo < 1 || lo >= hi || hi > i128::from(layout.count?) { return None; }
        let elem = self.ty(place);
        if names::int_tag(&elem).is_none() && !names::is_float(&elem) { return None; }
        if !prefix.iter().all(|s| matches!(s.kind, StmtKind::Let { .. }) && self.pure_stmt(s))
            || !self.pure_stmt(last) { return None; }
        let mut read = None;
        for s in &body.kind {
            stmt_exprs(s, &mut |e| {
                if let ExprKind::Index(src, idx) = &e.kind && same_fields(src, base)
                    && let ExprKind::Binary(BinaryOp::Sub, v, one) = &idx.kind
                    && matches!(&v.kind, ExprKind::Name(n) if n == var) && const_int(one) == Some(1) {
                    read = Some(e as *const Expr as usize);
                }
            });
        }
        let read = read?;
        let plan = self.plan(base);
        let lv = self.resolve(&plan);
        let ct = self.c_ty(&elem);
        let temp = self.temp();
        // GCC schedules the direct load faster; keep its memory dependency unchanged.
        let seed = format!("#ifdef __clang__\nconst bool {temp}forward = true;\n#else\n\
            const bool {temp}forward = false;\n#endif\n{ct} {temp} = {temp}forward ? {lv}.e[{}u] : 0;", lo - 1);
        Some(ArrayCarry { read, seed, update: format!("if ({temp}forward) {temp} = {lv}.e[{i}];"), temp })
    }

    /// Only scalar writes and header-preserving control flow, including nested loop bounds.
    fn stable_loop_headers<'b>(&mut self, body: &'b Block, bases: &mut Vec<&'b Expr>) -> bool {
        body.kind.iter().all(|s| match &s.kind {
            StmtKind::For { iter: ForIter::Range(lo, hi), body, .. } =>
                pure_expr(lo) && pure_expr(hi) && self.stable_loop_headers(body, bases),
            StmtKind::While { cond, body } => pure_expr(cond) && self.stable_loop_headers(body, bases),
            _ if self.pure_stmt(s) => {
                stmt_exprs(s, &mut |e| {
                    if let ExprKind::Index(base, _) = &e.kind && field_path(base)
                        && self.ct().try_layout(&self.ty(base)).is_some_and(|l| l.kind == "seq") {
                        bases.push(base);
                    }
                });
                true
            }
            _ => false,
        })
    }

    /// Facts about the body of `for name in lo..hi` (`usize`) that let each chunk read its sequence
    /// headers once and, when the chunk is proved free of traps, run without per-element checks.
    /// `None` when the body can change a header (it calls, moves, builds or stores aggregates, or
    /// nests loops, matches or returns) or can trap other than in an affine element access.
    fn chunk_body<'b>(&mut self, name: &str, ty: &str, body: &'b Block) -> Option<ChunkBody<'b>> {
        if !body.kind.iter().all(|s| self.pure_stmt(s)) { return None; }
        let mut seqs: Vec<&'b Expr> = Vec::new();
        for s in &body.kind {
            stmt_exprs(s, &mut |e| if let ExprKind::Index(base, _) = &e.kind && field_path(base)
                && !seqs.iter().any(|x| std::ptr::eq(*x, base.as_ref())) { seqs.push(base) });
        }
        seqs.retain(|base| self.ct().try_layout(&self.ty(base)).is_some_and(|l| l.kind == "seq"));
        if seqs.is_empty() || ty != "usize" { return None; }
        // Snapshots alone are not kept: in a body with many live values the headers held in
        // registers displace the loop state (physics `jacobi` ran 5% slower, tk-55ee78). They pay
        // off with the proved chunk, which needs them.
        let (fast, lets) = self.fast_body(name, body, &seqs)?;
        Some(ChunkBody { name: name.into(), body, seqs, fast, lets, inner: Vec::new() })
    }

    /// A rectangular nest can have scalar work before descending (e.g. a row coefficient).
    /// Never speculate a trapping bound: evaluate invariant bound trees with the same wrapping
    /// arithmetic and fit predicates as indices. A rejected proof executes the original nest.
    fn nest_body<'b>(&mut self, name: &str, body: &'b Block) -> Option<ChunkBody<'b>> {
        let mut inner = Vec::new();
        let mut axes = vec![name];
        let mut parts = Vec::new();
        let mut block = body;
        while let Some((stmt, prefix)) = block.kind.split_last()
            && let StmtKind::For { name, iter: ForIter::Range(lo, hi), body } = &stmt.kind
        {
            if self.ty(lo) != "usize" || axes.contains(&name.as_str()) { return None; }
            axes.push(name);
            parts.push(prefix);
            inner.push(Axis { stmt, name, lo, hi, body });
            block = body;
        }
        if inner.is_empty() { return None; }
        parts.push(&block.kind);
        let mut written = Vec::new();
        let mut seqs = Vec::new();
        for part in &parts {
            collect_written(part, &mut written)?;
            for s in *part {
                if !self.pure_stmt(s) { return None; }
                stmt_exprs(s, &mut |e| if let ExprKind::Index(base, _) = &e.kind && field_path(base) {
                    seqs.push(base.as_ref());
                });
            }
        }
        if axes.iter().any(|a| written.iter().any(|n| n == a) || self.try_lookup(a).is_some()) { return None; }
        seqs.retain(|base| self.ct().try_layout(&self.ty(base)).is_some_and(|l| l.kind == "seq"));
        if seqs.is_empty() { return None; }
        let mut f = FastScan { var: name, inner: &axes[1..], written: &written, seqs: &seqs,
            accesses: Vec::new(), lets: Vec::new(), let_checks: Vec::new(), opaque: Vec::new(), ok: true };
        for axis in &inner {
            if self.affine(&f, axis.lo) != Some(false) || self.affine(&f, axis.hi) != Some(false) { return None; }
        }
        for part in parts {
            self.fast_stmts(&mut f, part);
            if !f.ok { return None; }
        }
        if f.accesses.is_empty() || f.accesses.len() + f.let_checks.len() > 16 { return None; }
        let (fast, lets) = (f.accesses, f.let_checks);
        Some(ChunkBody { name: name.into(), body, inner, seqs, fast, lets })
    }

    /// No statement can write a sequence header, release storage or poll.
    fn pure_stmt(&mut self, s: &Stmt) -> bool {
        match &s.kind {
            StmtKind::Let { ty, value, .. } => {
                let ty = match ty { Some(t) => self.written(t), None => self.ty(value) };
                !self.ct().is_aggregate(&ty) && pure_expr(value)
            }
            StmtKind::Assign { place, value, .. } => {
                let ty = self.ty(place);
                !self.ct().is_aggregate(&ty) && !self.ct().try_layout(&ty).is_some_and(|t| t.kind == "handle")
                    && is_place(place) && pure_expr(place) && pure_expr(value)
            }
            StmtKind::If { cond, then, otherwise } => {
                pure_expr(cond) && then.kind.iter().all(|s| self.pure_stmt(s)) && match otherwise {
                    None => true,
                    Some(Else::If(s)) => self.pure_stmt(s),
                    Some(Else::Block(b)) => b.kind.iter().all(|s| self.pure_stmt(s)),
                }
            }
            StmtKind::Assert(e) => pure_expr(e),
            StmtKind::Break | StmtKind::Continue => true,
            _ => false,
        }
    }

    /// The accesses of a body that can run unchecked once its chunk is proved. The body consists
    /// of lets, stores and `if` statements; its floating-point arithmetic, comparisons, bitwise
    /// operations and remainders by nonzero literals cannot trap. Every `usize` addition,
    /// subtraction and multiplication is part of a sequence index or of a `usize` let: a tree
    /// over the loop variable `j`, `usize` literals, unwritten locals and earlier such lets, in
    /// which `j` occurs at most once, never multiplied or subtracted. Every value in such a tree
    /// is non-decreasing in `j`, so the chunk's first and last iterations bound all others.
    fn fast_body<'b>(&mut self, var: &str, body: &'b Block, seqs: &[&'b Expr]) -> Option<(Vec<Access<'b>>, Vec<LetCheck<'b>>)> {
        let mut written = vec![var.to_string()];
        collect_written(&body.kind, &mut written)?;
        let mut f = FastScan { var, inner: &[], written: &written, seqs, accesses: Vec::new(), lets: Vec::new(),
            let_checks: Vec::new(), opaque: Vec::new(), ok: true };
        self.fast_stmts(&mut f, &body.kind);
        // Each access adds a few comparisons to the chunk's guard.
        (f.ok && f.accesses.len() + f.let_checks.len() <= 16).then_some((f.accesses, f.let_checks))
    }

    fn fast_stmts<'b>(&mut self, f: &mut FastScan<'_, 'b>, stmts: &'b [Stmt]) {
        for s in stmts {
            match &s.kind {
                StmtKind::Let { name, ty, value, .. } => {
                    let ty = match ty { Some(t) => self.written(t), None => self.ty(value) };
                    // A shadowed loop variable or let would make an index mean something else.
                    if name == f.var || f.lets.iter().any(|(n, _, _)| n == name) { f.ok = false; return; }
                    if let Some(var) = (ty == "usize").then(|| self.affine(f, value)).flatten() {
                        // Guarded like an index, without a bound, even if no index uses it.
                        f.let_checks.push((value, f.lets.clone()));
                        f.lets.push((name.clone(), value, var));
                    } else {
                        if names::int_tag(&ty).is_some() && !self.quiet_int(value) { f.ok = false; return; }
                        self.fast_expr(f, value);
                        // Not affine: no index may use it.
                        f.lets.push((name.clone(), value, false));
                        f.opaque.push(name.clone());
                    }
                }
                StmtKind::Assign { place, op, value } => {
                    let ty = self.ty(place);
                    match op {
                        AssignOp::Set => {}
                        AssignOp::Compound(BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul | BinaryOp::Div)
                            if names::is_float(&ty) => {}
                        AssignOp::Compound(_) => { f.ok = false; return; }
                    }
                    if names::int_tag(&ty).is_some() && !self.quiet_int(value) { f.ok = false; return; }
                    self.fast_expr(f, value);
                    match &place.kind {
                        // A plain local declared before the loop (the body's own lets are immutable here).
                        ExprKind::Name(n) if n != f.var && !f.lets.iter().any(|(l, _, _)| l == n)
                            && self.lookup(n).lv.starts_with("v_") => {}
                        ExprKind::Index(..) => self.fast_access(f, place, true),
                        _ => { f.ok = false; return; }
                    }
                }
                StmtKind::If { cond, then, otherwise } => {
                    if !self.quiet_bool(f, cond) { f.ok = false; return; }
                    let lets = f.lets.len();
                    self.fast_stmts(f, &then.kind);
                    f.lets.truncate(lets);
                    match otherwise {
                        None => {}
                        Some(Else::Block(b)) => self.fast_stmts(f, &b.kind),
                        Some(Else::If(s)) => self.fast_stmts(f, std::slice::from_ref(s.as_ref())),
                    }
                    f.lets.truncate(lets);
                }
                _ => { f.ok = false; return; }
            }
            if !f.ok { return; }
        }
    }

    /// An integer expression that cannot trap and needs no guard: literals, names, bitwise
    /// operations and remainders by nonzero literals.
    fn quiet_int(&mut self, e: &Expr) -> bool {
        if names::int_tag(&self.ty(e)).is_none() { return false; }
        match &e.kind {
            ExprKind::Integer(_) | ExprKind::Name(_) => true,
            _ if scalar_literal(e) => true,
            ExprKind::Binary(BinaryOp::BitAnd | BinaryOp::BitOr | BinaryOp::BitXor, l, r) => self.quiet_int(l) && self.quiet_int(r),
            ExprKind::Binary(BinaryOp::Rem, l, r) => const_int(r).is_some_and(|v| v != 0) && self.quiet_int(l),
            _ => false,
        }
    }

    /// A condition of an `if` in a proved chunk.
    fn quiet_bool<'b>(&mut self, f: &mut FastScan<'_, 'b>, e: &'b Expr) -> bool {
        match &e.kind {
            ExprKind::Bool(_) => true,
            ExprKind::Unary(UnaryOp::Not, inner) => self.quiet_bool(f, inner),
            ExprKind::Binary(op, l, r) if relation(*op).is_some() => {
                let operand = self.ty(l);
                if self.ct().try_layout(&operand).is_some_and(|t| t.kind == "handle") { return false; }
                if names::int_tag(&operand).is_some() { self.quiet_int(l) && self.quiet_int(r) }
                else { self.fast_expr(f, l); self.fast_expr(f, r); f.ok }
            }
            _ => false,
        }
    }

    fn fast_expr<'b>(&mut self, f: &mut FastScan<'_, 'b>, e: &'b Expr) {
        let ty = self.ty(e);
        if self.ct().is_aggregate(&ty) { f.ok = false; return; }
        match &e.kind {
            // A body let that is not affine stays opaque; reading any scalar name cannot trap.
            ExprKind::Integer(_) | ExprKind::Float(_) | ExprKind::Bool(_) | ExprKind::Name(_) => {}
            _ if scalar_literal(e) => {}
            ExprKind::Field(..) if field_path(e) => {}
            ExprKind::Index(..) => self.fast_access(f, e, false),
            ExprKind::Binary(op, l, r) => {
                let operand = self.ty(l);
                if names::int_tag(&operand).is_some() {
                    if !self.quiet_int(e) && !(relation(*op).is_some() && self.quiet_int(l) && self.quiet_int(r)) {
                        f.ok = false;
                    }
                    return;
                }
                let float = names::is_float(&operand) && matches!(op, BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul | BinaryOp::Div);
                let compare = relation(*op).is_some() && !self.ct().try_layout(&operand).is_some_and(|t| t.kind == "handle");
                if !(float || compare) { f.ok = false; return; }
                self.fast_expr(f, l);
                self.fast_expr(f, r);
            }
            ExprKind::Unary(UnaryOp::Neg, inner) if names::is_float(&ty) => self.fast_expr(f, inner),
            ExprKind::Unary(UnaryOp::Not, inner) => self.fast_expr(f, inner),
            _ => f.ok = false,
        }
    }

    fn fast_access<'b>(&mut self, f: &mut FastScan<'_, 'b>, e: &'b Expr, write: bool) {
        let ExprKind::Index(base, idx) = &e.kind else { f.ok = false; return };
        let elem = self.ty(e);
        if !f.seqs.iter().any(|s| std::ptr::eq(*s, base.as_ref())) || self.ct().is_aggregate(&elem)
            || self.affine(f, idx).is_none() {
            f.ok = false;
            return;
        }
        f.accesses.push(Access { index: e, base, idx, lets: f.lets.clone(), write });
    }

    /// `Some(depends on j)` when `e` is a monotone affine `usize` tree (see `fast_body`).
    fn affine(&mut self, f: &FastScan<'_, '_>, e: &Expr) -> Option<bool> {
        if self.ty(e) != "usize" { return None; }
        match &e.kind {
            ExprKind::Integer(_) => Some(false),
            ExprKind::Name(n) if n == f.var || f.inner.contains(&n.as_str()) => Some(true),
            ExprKind::Name(n) => match f.lets.iter().rev().find(|(l, _, _)| l == n) {
                Some((_, _, var)) if !f.opaque.contains(n) => Some(*var),
                Some(_) => None,
                None => (!f.written.contains(n) && self.lookup(n).lv.starts_with("v_")).then_some(false),
            },
            ExprKind::Binary(op @ (BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul), l, r) => {
                let (a, b) = (self.affine(f, l)?, self.affine(f, r)?);
                match op {
                    BinaryOp::Add if !(a && b) || !f.inner.is_empty() => Some(a || b),
                    BinaryOp::Sub if !b => Some(a),
                    BinaryOp::Mul if (!a && !b) || (!f.inner.is_empty() && !(a && b)) => Some(a || b),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// Emitted at the start of each chunk `[i, e)`, after its poll: snapshots of the headers and a
    /// guard that proves, without trapping, every affine evaluation and bounds check of the whole
    /// chunk, then a copy of the chunk without per-element checks, which leaves `i == e`.
    /// Otherwise the original checked loop that follows runs the chunk and traps exactly where it
    /// always did.
    fn chunk_prologue(&mut self, chunk: &ChunkBody<'_>, site: u32, i: &str, e: &str, nest: Option<(bool, bool)>) {
        let mut snaps = HashMap::new();
        for base in &chunk.seqs {
            let plan = self.plan(base);
            let lv = self.resolve(&plan);
            let snap = match self.seq_snaps.iter().find(|(l, _)| *l == lv) {
                Some((_, t)) => t.clone(),
                None => {
                    let t = self.temp();
                    let bty = self.ty(base);
                    let c = self.c_ty(&bty);
                    self.line(&format!("const {c} {t} = {lv};"));
                    self.seq_snaps.push((lv, t.clone()));
                    t
                }
            };
            snaps.insert(*base as *const Expr as usize, snap);
        }
        // The element storage of each distinct sequence, with its element type and whether the
        // chunk writes it, and the storage each access uses.
        let mut stores: Vec<Store> = Vec::new();
        let mut storage = HashMap::new();
        for a in &chunk.fast {
            let snap = &snaps[&(a.base as *const Expr as usize)];
            let k = match stores.iter().position(|s| s.snap == *snap) {
                Some(k) => k,
                None => {
                    let elem = self.ty(a.index);
                    stores.push(Store { snap: snap.clone(), elem: self.c_ty(&elem), written: false });
                    stores.len() - 1
                }
            };
            stores[k].written |= a.write;
            storage.insert(a.index as *const Expr as usize, k);
        }
        let one = names::int_const("usize", 1).unwrap();
        let last = self.let_temp("usize", &format!("zorn_wrapping_sub_usize({e}, {one})"));
        let ok = self.let_temp("bool", &format!("({i} < {e})"));
        let mut memo = HashMap::new();
        let mut ranges = Vec::new();
        for axis in &chunk.inner {
            let (lo, lo_ok) = self.guard_value(axis.lo, &[], false, &[], &mut memo);
            let (hi, hi_ok) = self.guard_value(axis.hi, &[], false, &[], &mut memo);
            self.line(&format!("{ok} = {ok} && {lo_ok} && {hi_ok} && {lo} < {hi};"));
            ranges.push((lo, hi));
        }
        let mut low_axes = vec![(chunk.name.as_str(), i.to_owned())];
        // The largest value of each induction variable is attained at the high corner.
        let mut high_axes = vec![(chunk.name.as_str(), last)];
        for (axis, (lo, hi)) in chunk.inner.iter().zip(&ranges) {
            let last = self.let_temp("usize", &format!("zorn_wrapping_sub_usize({hi}, {one})"));
            low_axes.push((axis.name, lo.clone()));
            high_axes.push((axis.name, last));
        }
        // A single-axis sum can be bounded without evaluating the sum or any of its partial sums.
        if nest.is_none() || !chunk.inner.is_empty() || !self.sum_bounds(chunk, &storage, &stores, &high_axes[0].1, &ok) {
            let mut endpoints = |slf: &mut Self, expr: &Expr, lets: &[ScopedLet<'_>]| {
                let (_, low_ok) = slf.guard_value(expr, &low_axes, false, lets, &mut memo);
                let (high, high_ok) = slf.guard_value(expr, &high_axes, true, lets, &mut memo);
                (high, low_ok, high_ok)
            };
            let mut seen = Vec::new();
            for a in &chunk.fast {
                let snap = snaps[&(a.base as *const Expr as usize)].clone();
                // The same index text means the same value only under the same let declarations.
                let key = (snap.clone(), self.prog.source.get(a.idx.span.start..a.idx.span.end),
                    a.lets.iter().map(|(_, v, _)| *v as *const Expr as usize).collect::<Vec<_>>());
                if seen.contains(&key) { continue; }
                seen.push(key);
                let (high, first_ok, last_ok) = endpoints(self, a.idx, &a.lets);
                let len = self.let_temp("usize", &format!("{snap}.len"));
                self.line(&format!("{ok} = {ok} && {first_ok} && {last_ok} && {high} < {len};"));
            }
            // A `usize` let of the body that no index uses is still evaluated by the copy.
            for (value, lets) in &chunk.lets {
                let (_, first_ok, last_ok) = endpoints(self, value, lets);
                self.line(&format!("{ok} = {ok} && {first_ok} && {last_ok};"));
            }
        }
        let outline = self.chunks.is_some();
        if outline {
            // The helper's storage is `restrict`: nothing the chunk writes may be reached through
            // the storage of another sequence. Addresses are compared as integers.
            let mut ranges: Vec<Option<(String, String)>> = vec![None; stores.len()];
            for x in 0..stores.len() {
                for y in x + 1..stores.len() {
                    if !stores[x].written && !stores[y].written { continue; }
                    let (x0, x1) = self.storage_range(&stores[x], &mut ranges[x]);
                    let (y0, y1) = self.storage_range(&stores[y], &mut ranges[y]);
                    self.line(&format!("{ok} = {ok} && ({x1} <= {y0} || {y1} <= {x0});"));
                }
            }
        }
        self.line("/* zorn_proved_chunk */");
        self.open(&format!("if ({ok}) {{"));
        if outline {
            self.chunk_helper(chunk, site, &stores, &storage, i, e, &ranges, nest);
        } else {
            let ptrs: Vec<String> = stores.iter().map(|s| format!("(({} *){}.data)", s.elem, s.snap)).collect();
            self.proved_loop(chunk, i, e, &storage, &ptrs);
        }
        self.close("}");
    }

    /// `[data, data + len * size)` of a sequence's elements as integer addresses, declared once.
    fn storage_range(&mut self, store: &Store, range: &mut Option<(String, String)>) -> (String, String) {
        if let Some(r) = range { return r.clone(); }
        let start = self.let_temp("usize", &format!("(uintptr_t){}.data", store.snap));
        let end = self.let_temp("usize", &format!("zorn_wrapping_add_usize({start}, zorn_wrapping_mul_usize({}.len, sizeof({})))",
            store.snap, store.elem));
        range.insert((start, end)).clone()
    }

    /// `for (; i < e; ++i)` over the copy of a chunk body whose element accesses use, without
    /// checks, the pointers `ptrs` (C expressions indexed by `storage`).
    fn proved_loop(&mut self, chunk: &ChunkBody<'_>, i: &str, e: &str, storage: &HashMap<usize, usize>, ptrs: &[String]) {
        self.open(&format!("for (; {i} < {e}; {i} = zorn_wrapping_add_usize({i}, 1)) {{"));
        self.scopes.push(Vec::new());
        let j = names::local(&chunk.name);
        self.line(&format!("size_t {j} = {i};"));
        self.bind(&chunk.name, j, "usize");
        self.open("{");
        self.scopes.push(Vec::new());
        let bases: HashMap<usize, String> = storage.iter().map(|(&index, &k)| (index, ptrs[k].clone())).collect();
        self.fast_stmts_emit(&chunk.body.kind, &bases);
        self.scopes.pop();
        self.close("}");
        self.scopes.pop();
        self.close("}");
    }

    /// Runs the proved copy of a chunk in an always inlined helper whose element storage
    /// parameters are `restrict`-qualified, so that the C compiler can vectorize it without a
    /// run-time alias test (GCC's `-O2` cost model never adds one). The guard proved that no
    /// storage the chunk writes overlaps the storage of another of its sequences; the body cannot
    /// assign a field, and a local or borrowed scalar it reads is never element storage that it
    /// writes, because an `inout` borrow is exclusive. The helper takes the scalars the body reads
    /// by value, and the locals it assigns and the aggregates it reads (fields) by address.
    fn chunk_helper(&mut self, chunk: &ChunkBody<'_>, site: u32, stores: &[Store], storage: &HashMap<usize, usize>,
        i: &str, e: &str, ranges: &[(String, String)], nest: Option<(bool, bool)>)
    {
        let mut params = vec!["zorn_ctx_t *ctx".to_string()];
        let mut args = vec!["ctx".to_string()];
        let mut ptrs = Vec::new();
        for s in stores {
            let q = if s.written { "" } else { "const " };
            let t = self.temp();
            params.push(format!("{q}{} *restrict {t}", s.elem));
            args.push(format!("({q}{} *){}.data", s.elem, s.snap));
            ptrs.push(t);
        }
        let mut assigned = Vec::new();
        let mut used: Vec<String> = Vec::new();
        for body in std::iter::once(chunk.body).chain(chunk.inner.iter().map(|a| a.body)) {
            assigned.extend(assigned_names(&body.kind));
            for s in &body.kind {
                stmt_exprs(s, &mut |x| if let ExprKind::Name(n) = &x.kind && *n != chunk.name && !used.contains(n) {
                    used.push(n.clone());
                });
            }
        }
        let mut rebound = Vec::new();
        for name in used {
            // A name that only the body declares is bound where the copy declares it.
            let Some(b) = self.try_lookup(&name) else { continue };
            let c = self.c_ty(&b.ty);
            let t = self.temp();
            let lv = if assigned.contains(&name) || self.ct().is_aggregate(&b.ty) {
                let q = if assigned.contains(&name) { "" } else { "const " };
                params.push(format!("{q}{c} *{t}"));
                args.push(format!("&({})", b.lv));
                format!("(*{t})")
            } else {
                params.push(format!("{c} {t}"));
                args.push(b.lv);
                t
            };
            rebound.push((name, Binding { lv, ty: b.ty }));
        }
        let (from, to) = (self.temp(), self.temp());
        params.extend([format!("size_t {from}"), format!("size_t {to}")]);
        args.extend([i.to_string(), e.to_string()]);
        let mut dims = Vec::new();
        if let Some((short, entry)) = nest {
            dims.push(NestDim { lo: from.clone(), hi: to.clone(), site, short, entry });
            for (a, (lo, hi)) in chunk.inner.iter().zip(ranges) {
                let (l, h) = (self.temp(), self.temp());
                params.extend([format!("size_t {l}"), format!("size_t {h}")]);
                args.extend([lo.clone(), hi.clone()]);
                let short = const_int(a.lo).zip(const_int(a.hi)).is_some_and(|(x,y)| y-x <= i128::from(STRIP_ITERS));
                dims.push(NestDim { lo: l, hi: h, site: self.nest_sites[&a.stmt.span.start], short, entry: false });
            }
        }
        // Lower the body into the helper, with its names bound to the parameters and no slot or
        // header of the caller in reach.
        let out = std::mem::take(&mut self.out);
        let indent = std::mem::replace(&mut self.indent, 1);
        let slots = std::mem::replace(&mut self.slot_scopes, vec![HashMap::new()]);
        let snaps = std::mem::take(&mut self.seq_snaps);
        self.scopes.push(rebound);
        if dims.is_empty() {
            self.proved_loop(chunk, &from, &to, storage, &ptrs);
        } else {
            let bases = storage.iter().map(|(&idx, &k)| (idx, ptrs[k].clone())).collect();
            let single = dims.iter().filter(|d| !d.short).map(|d|
                format!("zorn_wrapping_sub_usize({}, {}) <= {STRIP_ITERS}u", d.hi, d.lo)).collect::<Vec<_>>();
            if single.is_empty() {
                self.proved_nest(chunk, &dims, &bases, 0, true);
            } else {
                // Select once, not once per row. Dynamic loops still have their terminal poll.
                self.open(&format!("if ({}) {{", single.join(" && ")));
                self.proved_nest(chunk, &dims, &bases, 0, true);
                self.close("}");
                self.open("else {");
                self.proved_nest(chunk, &dims, &bases, 0, false);
                self.close("}");
            }
        }
        self.scopes.pop();
        self.seq_snaps = snaps;
        self.slot_scopes = slots;
        self.indent = indent;
        let body = std::mem::replace(&mut self.out, out);
        let name = format!("zorn_g_chunk{site}");
        let helper = format!("static inline __attribute__((always_inline)) void {name}({})\n{{\n{body}}}\n\n", params.join(", "));
        if let Some(sink) = self.chunks.as_mut() { sink.push_str(&helper); }
        self.line(&format!("{name}({});", args.join(", ")));
        if nest.is_some() { self.line(&format!("goto zorn_g_nest_done{site};")); }
        else { self.line(&format!("{i} = {e};")); }
    }

    fn proved_nest(&mut self, chunk: &ChunkBody<'_>, dims: &[NestDim], bases: &HashMap<usize, String>,
        depth: usize, single: bool)
    {
        let dim = &dims[depth];
        let (name, body) = if depth == 0 { (chunk.name.as_str(), chunk.body) }
            else { let axis = &chunk.inner[depth - 1]; (axis.name, axis.body) };
        let leaf = depth + 1 == dims.len();
        let emit = |slf: &mut Self, prefix: &[Stmt], tail: &[Stmt]| {
            let i = slf.let_temp("usize", &dim.lo);
            let label = if dim.short || single { slf.short_open(dim.site, "usize", &i, &dim.hi, dim.entry, None, None) }
                else { slf.strip_open(dim.site, "usize", "usize", &i, &dim.hi, dim.entry, None) };
            slf.scopes.push(Vec::new());
            slf.bind(name, i, "usize");
            slf.fast_stmts_emit(prefix, bases);
            slf.fast_stmts_emit(tail, bases);
            if !leaf { slf.proved_nest(chunk, dims, bases, depth + 1, single); }
            slf.scopes.pop();
            slf.counted_close(label);
            if single && !dim.short { slf.line(&format!("zorn_safepoint(ctx, {}u);", dim.site)); }
        };
        // A branch on invariant scalar locals hides even disjoint stencil loads from GCC's
        // vectorizer. Choose the arm before the row, leaving all prefix work inside the loop.
        if leaf && single && let Some((last, prefix)) = body.kind.split_last()
            && let StmtKind::If { cond, then, otherwise: Some(Else::Block(other)) } = &last.kind
        {
            let mut written = vec![name.to_owned()];
            collect_written(&body.kind, &mut written).expect("proved body");
            let mut stable = true;
            visit_all(cond, &mut |e| match &e.kind {
                ExprKind::Integer(_) | ExprKind::Bool(_) | ExprKind::Binary(..) | ExprKind::Unary(..) => {}
                ExprKind::Name(n) if !written.contains(n) && self.ty(e) == "usize" => {}
                _ => stable = false,
            });
            if stable {
                let c = self.fast_value(cond, bases);
                self.open(&format!("if ({c}) {{"));
                emit(self, prefix, &then.kind);
                self.close("}");
                self.open("else {");
                emit(self, prefix, &other.kind);
                self.close("}");
                return;
            }
        }
        let stmts = if leaf { &body.kind[..] } else { &body.kind[..body.kind.len()-1] };
        emit(self, stmts, &[]);
    }

    /// Evaluate monotone trees at opposite corners of the iteration box. Invariants share a
    /// cache entry across corners; varying lets are expanded at most once per endpoint.
    fn guard_value(&mut self, e: &Expr, axes: &[(&str, String)], high: bool, lets: &[ScopedLet<'_>],
        memo: &mut HashMap<(usize, bool), (String, String)>) -> (String, String)
    {
        let key = (e as *const Expr as usize, high && varies(e, axes, lets));
        if let Some(v) = memo.get(&key) { return v.clone(); }
        let v = match &e.kind {
            ExprKind::Binary(op, l, r) => {
                let (a, fa) = self.guard_value(l, axes, high, lets, memo);
                let (b, fb) = self.guard_value(r, axes, high, lets, memo);
                let fa = if fa == "true" { String::new() } else { format!("{fa} && ") };
                let fb = if fb == "true" { String::new() } else { format!("{fb} && ") };
                let (fits, v) = match op {
                    BinaryOp::Add => (format!("({fa}{fb}{a} <= zorn_wrapping_sub_usize(SIZE_MAX, {b}))"),
                        format!("zorn_wrapping_add_usize({a}, {b})")),
                    BinaryOp::Sub => (format!("({fa}{fb}{a} >= {b})"), format!("zorn_wrapping_sub_usize({a}, {b})")),
                    // Factors below 2^32 cannot overflow. A larger factor leaves the chunk to the
                    // checked loop: an exact test (a division, even one never reached) made GCC
                    // lay out the guard ~12% slower on gemm, and element indexes are below 2^32.
                    _ => {
                        let small = names::int_const("usize", i128::from(u32::MAX)).unwrap();
                        (format!("({fa}{fb}{a} <= {small} && {b} <= {small})"), format!("zorn_wrapping_mul_usize({a}, {b})"))
                    }
                };
                let fits = self.let_temp("bool", &fits);
                (self.let_temp("usize", &v), fits)
            }
            ExprKind::Name(n) if let Some((_, at)) = axes.iter().find(|(var, _)| var == n) => (at.clone(), "true".into()),
            // An affine let of the body, with the lets in scope where it was declared.
            ExprKind::Name(n) if let Some(k) = lets.iter().rposition(|(l, _, _)| l == n) => {
                let value = lets[k].1;
                self.guard_value(value, axes, high, &lets[..k], memo)
            }
            _ => (self.value(e, false), "true".into()),
        };
        memo.insert(key, v.clone());
        v
    }

    fn fast_stmts_emit(&mut self, stmts: &[Stmt], bases: &HashMap<usize, String>) {
        for s in stmts {
            match &s.kind {
                StmtKind::Let { name, ty, value, .. } => {
                    let ty = match ty { Some(t) => self.written(t), None => self.ty(value) };
                    let v = self.fast_value(value, bases);
                    let local = names::local(name);
                    let c = self.c_ty(&ty);
                    self.line(&format!("{c} {local} = {v};"));
                    self.bind(name, local, &ty);
                }
                StmtKind::Assign { place, op, value } => {
                    let ty = self.ty(place);
                    let v = self.fast_value(value, bases);
                    let lv = self.fast_place(place, bases);
                    match op {
                        AssignOp::Set => self.line(&format!("{lv} = {v};")),
                        AssignOp::Compound(op) => {
                            let p = self.temp();
                            let c = self.c_ty(&ty);
                            self.line(&format!("{c} *{p} = &({lv});"));
                            let r = self.binary_op(*op, &ty, &format!("(*{p})"), &v, 0);
                            self.line(&format!("*{p} = {r};"));
                        }
                    }
                }
                StmtKind::If { cond, then, otherwise } => {
                    let c = self.fast_value(cond, bases);
                    self.open(&format!("if ({c}) {{"));
                    self.scopes.push(Vec::new());
                    self.fast_stmts_emit(&then.kind, bases);
                    self.scopes.pop();
                    match otherwise {
                        None => self.close("}"),
                        Some(other) => {
                            self.close("}");
                            self.open("else {");
                            self.scopes.push(Vec::new());
                            match other {
                                Else::Block(b) => self.fast_stmts_emit(&b.kind, bases),
                                Else::If(s) => self.fast_stmts_emit(std::slice::from_ref(s.as_ref()), bases),
                            }
                            self.scopes.pop();
                            self.close("}");
                        }
                    }
                }
                _ => self.prog.fail("statement outside a proved chunk".into()),
            }
        }
    }

    fn fast_place(&mut self, e: &Expr, bases: &HashMap<usize, String>) -> String {
        match (&e.kind, bases.get(&(e as *const Expr as usize))) {
            (ExprKind::Index(_, idx), Some(ptr)) => {
                let ptr = ptr.clone();
                let i = self.fast_value(idx, bases);
                // The guard proved `i < len` for the whole chunk.
                format!("{ptr}[{i}]")
            }
            _ => { let plan = self.plan(e); self.resolve(&plan) }
        }
    }

    /// A value in a proved chunk. Affine `usize` arithmetic wraps: the guard proved it exact.
    fn fast_value(&mut self, e: &Expr, bases: &HashMap<usize, String>) -> String {
        let ty = self.ty(e);
        match &e.kind {
            ExprKind::Index(..) => { let lv = self.fast_place(e, bases); self.let_temp(&ty, &lv) }
            ExprKind::Binary(op, l, r) => {
                let operand = self.ty(l);
                let a = self.fast_value(l, bases);
                let b = self.fast_value(r, bases);
                let expr = match op {
                    BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul if operand == "usize" => {
                        let name = match op { BinaryOp::Add => "add", BinaryOp::Sub => "sub", _ => "mul" };
                        format!("zorn_wrapping_{name}_usize({a}, {b})")
                    }
                    // Floating-point operations, comparisons, bitwise operations and remainders by
                    // nonzero literals: their helpers never trap.
                    _ => self.binary_op(*op, &operand, &a, &b, 0),
                };
                self.let_temp(&ty, &expr)
            }
            ExprKind::Unary(UnaryOp::Neg, inner) if !scalar_literal(e) => {
                let v = self.fast_value(inner, bases);
                self.let_temp(&ty, &format!("-({v})"))
            }
            ExprKind::Unary(UnaryOp::Not, inner) => {
                let v = self.fast_value(inner, bases);
                self.let_temp(&ty, &format!("!{v}"))
            }
            _ => self.value(e, false),
        }
    }

    fn match_stmt(&mut self, s: &Stmt, value: &Expr, arms: &[MatchArm], body_start: usize) {
        let ty = self.ty(value);
        let v = self.value(value, true);
        let site = self.site_what(&s.span, self.header(s, body_start));
        let layout = self.ct().layout(&ty);
        let option = layout.kind == "option";
        let tagged = option || layout.kind == "payload_enum";
        // A consuming match (`move p`) or an owned rvalue temporary owns `v` (DESIGN.md §10.6.3):
        // an arm that does not bind an owned payload destroys `v` when the arm begins; a binder
        // takes the payload over. Place reads (`Name`, `Field`, `Index`) borrow an existing owner.
        let owns_scrutinee = self.drops.consumed.contains(&s.span.start)
            || !matches!(&value.kind, ExprKind::Name(_) | ExprKind::Field(..) | ExprKind::Index(..));
        let consumed = owns_scrutinee && !self.ct().is_copy(&ty);
        // Every valid discriminant gets a case; anything else is TRAP_INVALID_STATE.
        let all: Vec<(u32, String)> = if option {
            vec![(1, "Some".into()), (0, "None".into())]
        } else {
            layout.variants.iter().enumerate().map(|(i, v)| (i as u32, v.clone())).collect()
        };
        let mut covered: Vec<bool> = vec![false; all.len()];
        let scrutinee = if tagged { format!("{v}.tag") } else { v.clone() };
        self.open(&format!("switch ({scrutinee}) {{"));
        for arm in arms {
            let (pattern, body) = &arm.kind;
            let wanted: Vec<usize> = match pattern {
                Pattern::Variant(_, name) | Pattern::VariantPayload(_, name, _) => all.iter().position(|(_, n)| n == name).into_iter().collect(),
                Pattern::Some(_) => vec![0],
                Pattern::None => vec![1],
                Pattern::Wildcard => (0..all.len()).filter(|i| !covered[*i]).collect(),
            };
            let wanted: Vec<usize> = wanted.into_iter().filter(|i| !covered[*i]).collect();
            if wanted.is_empty() { continue; }
            let labels: Vec<String> = wanted.iter().map(|i| { covered[*i] = true; format!("case {}u:", all[*i].0) }).collect();
            self.line(&labels.join(" "));
            self.open("{");
            self.scopes.push(Vec::new());
            if let Pattern::Some(x) = pattern {
                let elem = self.ct().elem(&ty).to_string();
                let c = self.c_ty(&elem);
                self.line(&format!("{c} {} = {v}.value;", names::local(x)));
                self.bind(x, names::local(x), &elem);
            }
            let mut owns_payload = false;
            if let Pattern::VariantPayload(_, name, Some(x)) = pattern {
                let (index, payload) = self.ct().variant(&ty, name);
                let Some(payload) = payload else { self.prog.fail(format!("{name} has no payload in {}", self.func)); return };
                owns_payload = !self.ct().is_copy(payload);
                let c = self.c_ty(payload);
                self.line(&format!("{c} {} = {v}.payload.v{index};", names::local(x)));
                self.bind(x, names::local(x), payload);
            }
            if consumed && !owns_payload {
                let stmt = self.ct().drop_stmt(&ty, &v);
                self.line(&stmt);
            }
            self.block_body(body);
            self.scopes.pop();
            self.close("}");
            self.line("break;");
        }
        self.line(&format!("default: zorn_trap(ctx, ZORN_TRAP_INVALID_STATE, {site}u);"));
        self.close("}");
    }

    fn return_stmt(&mut self, s: &Stmt, value: Option<&Expr>) {
        let jumps = self.drops.jumps.get(&s.span.start).cloned().unwrap_or_default();
        match (self.ret.clone(), value) {
            (Ret::Scalar, Some(e)) => {
                // A scalar value is a constant or a temporary, unaffected by the destruction below.
                let v = self.value(e, false);
                self.drop_names(&jumps);
                self.line(&format!("return {v};"));
            }
            (Ret::Aggregate, Some(e)) => {
                self.build(e, "(*zorn_ret)");
                self.drop_names(&jumps);
                self.line("return;");
            }
            (Ret::Status, _) => {
                self.drop_names(&jumps);
                self.line("return 0;");
            }
            _ => {
                self.drop_names(&jumps);
                self.line("return;");
            }
        }
    }

    fn assign(&mut self, s: &Stmt, place: &Expr, op: AssignOp, value: &Expr) {
        let ty = self.ty(place);
        match op {
            AssignOp::Set if let ExprKind::Repeat(item, _) | ExprKind::ContextRepeat(item) = &value.kind => {
                // Preserve the RHS value across place resolution without an array temporary.
                // If interrupted during the store, the written prefix still contains valid values.
                let v = self.value(item, mutates(place));
                let plan = self.plan(place);
                let lv = self.resolve(&plan);
                self.repeat_into(&lv, &v, &ty, value);
            }
            AssignOp::Set => {
                // The right-hand side first, then the place, then the store (§4.7).
                let drops_old = self.drops.assignments.contains(&s.span.start);
                let v = if self.ct().is_aggregate(&ty) {
                    // A place is read directly unless the place expression can change it, or the
                    // old value is destroyed first (the source might lie inside it).
                    if is_place(value) && !mutates(place) && !drops_old {
                        self.value(value, false)
                    } else {
                        let t = self.decl_temp(&ty);
                        self.build(value, &t);
                        t
                    }
                } else {
                    self.value(value, mutates(place))
                };
                let plan = self.plan(place);
                let lv = self.resolve(&plan);
                if drops_old {
                    let stmt = self.ct().drop_stmt(&ty, &lv);
                    self.line(&stmt);
                }
                self.line(&format!("{lv} = {v};"));
            }
            AssignOp::Compound(op) => {
                let v = self.value(value, false);
                let plan = self.plan(place);
                let lv = self.resolve(&plan);
                let p = self.temp();
                let c = self.c_ty(&ty);
                self.line(&format!("{c} *{p} = &({lv});"));
                let site = self.site_what(&s.span, self.stmt_text(s));
                let r = self.binary_op(op, &ty, &format!("(*{p})"), &v, site);
                self.line(&format!("*{p} = {r};"));
            }
        }
        if self.ct().is_aggregate(&ty) || self.ct().try_layout(&ty).is_some_and(|t| t.kind == "handle") {
            self.forget_slots();
        }
    }

    // ----- places ------------------------------------------------------------------------------

    /// Evaluates the index expressions of a place (or the base value of a projection of a
    /// temporary) and returns the plan; no check runs yet.
    fn plan(&mut self, e: &Expr) -> Plan {
        // An extent is not storage: a borrow of it borrows a scalar temporary (§10.3).
        let extent = self.extent(e).is_some();
        match &e.kind {
            ExprKind::Name(n) => {
                let b = self.lookup(n);
                Plan { root: b.lv, projs: Vec::new(), drops: Vec::new() }
            }
            ExprKind::Move(inner) => {
                // A projection consumes the whole binding, not just its selected Copy field.
                let mut p = self.plan(inner);
                p.drops.push((p.root.clone(), self.ty(e)));
                p
            }
            ExprKind::Field(base, f) if !extent => {
                let mut p = self.plan(base);
                p.projs.push(Proj::Field(names::field(f)));
                p
            }
            ExprKind::Index(base, idx) => {
                let base_ty = self.ty(base);
                let mut p = self.plan(base);
                let i = self.value(idx, true);
                let site = self.site(&e.span);
                let layout = self.ct().layout(&base_ty);
                if layout.kind == "arena" {
                    let binding = match &idx.kind {
                        ExprKind::Name(n) => Some((n.clone(), self.mutation)),
                        _ => None,
                    };
                    p.projs.push(Proj::Arena { handle: i, binding, elem: layout.elem.clone().unwrap_or_default(), site });
                } else if layout.kind == "seq" {
                    p.projs.push(Proj::Seq { idx: i, elem: self.ct().elem(&base_ty).to_owned(), site });
                } else {
                    let len = layout.count.unwrap_or(0);
                    let bounded = matches!(&idx.kind, ExprKind::Name(n)
                        if self.range_bounds.iter().any(|(var, upper)| var == n && *upper <= len));
                    p.projs.push(Proj::Index { idx: i, check: (!bounded).then_some((len, site)) });
                }
                p
            }
            _ => {
                // A projection of a value: evaluate it into an addressable temporary.
                let ty = self.ty(e);
                let t = self.decl_temp(&ty);
                self.build(e, &t);
                let drops = if self.ct().is_copy(&ty) { Vec::new() } else { vec![(t.clone(), ty)] };
                Plan { root: t, projs: Vec::new(), drops }
            }
        }
    }

    /// The count `N` when `e` is the extent `p.len` of a fixed-array place `p: [T; N]` (§10.3); a
    /// struct field named `len` is an ordinary field.
    fn extent(&mut self, e: &Expr) -> Option<u32> {
        let ExprKind::Field(base, f) = &e.kind else { return None };
        if f != "len" || !is_place(base) { return None; }
        let ty = self.ty(base);
        self.ct().try_layout(&ty).filter(|l| l.kind == "array").and_then(|l| l.count)
    }

    /// Runs the checks of a plan in order and returns its lvalue.
    fn resolve(&mut self, plan: &Plan) -> String {
        let mut cur = plan.root.clone();
        for proj in &plan.projs {
            match proj {
                Proj::Field(f) => cur = format!("{cur}.{f}"),
                Proj::Index { idx, check } => {
                    cur = if let Some((len, site)) = check {
                        let t = self.let_temp("usize", &format!("zorn_index(ctx, {idx}, {len}u, {site}u)"));
                        format!("{cur}.e[{t}]")
                    } else { format!("{cur}.e[{idx}]") };
                }
                Proj::Seq { idx, elem, site } => {
                    // The same check on a header that cannot have changed since its chunk began.
                    if let Some((_, snap)) = self.seq_snaps.iter().rev().find(|(lv, _)| *lv == cur) { cur = snap.clone(); }
                    let t = self.temp();
                    let c = self.c_ty(elem);
                    self.line(&format!("{c} *{t} = ({c} *)zorn_seq_at(ctx, &({cur}), {idx}, sizeof({c}), {site}u);"));
                    cur = format!("(*{t})");
                }
                Proj::Arena { handle, binding, elem, site } => {
                    let key = binding.as_ref().filter(|(_, stamp)| *stamp == self.mutation)
                        .map(|(name, _)| (cur.clone(), name.clone()));
                    if let Some(ptr) = key.as_ref().and_then(|k| self.slot_scopes.iter().rev().find_map(|s| s.get(k))) {
                        cur = format!("(*{ptr})");
                        continue;
                    }
                    let t = self.temp();
                    let c = self.c_ty(elem);
                    self.line(&format!("{c} *{t} = ({c} *)zorn_arena_at(ctx, &({cur}), {handle}, {site}u);"));
                    cur = format!("(*{t})");
                    if let Some(k) = key { self.slot_scopes.last_mut().unwrap().insert(k, t); }
                }
            }
        }
        cur
    }

    /// The value of an lvalue at this point: scalars are always copied; aggregates are copied when
    /// something evaluated later in the same expression could change them.
    fn read(&mut self, lv: String, ty: &str, later: bool) -> String {
        if !self.ct().is_aggregate(ty) || later { self.let_temp(ty, &lv) } else { lv }
    }

    // ----- expressions -------------------------------------------------------------------------

    /// Evaluates `e` now and returns a side-effect-free C expression of its value. `later` says
    /// whether an operand evaluated after `e`, before the value is consumed, may mutate state.
    fn value(&mut self, e: &Expr, later: bool) -> String {
        let ty = self.ty(e);
        match &e.kind {
            ExprKind::Integer(lit) => self.int_lit(&ty, lit, false),
            ExprKind::Float(f) => self.float_lit(&ty, &f.decimal, false),
            ExprKind::Bool(b) => b.to_string(),
            ExprKind::String(s) => format!("((zorn_str_t){{{}, {}}})", names::c_string(s), names::int_const("usize", s.len() as i128).unwrap()),
            ExprKind::Unary(UnaryOp::Neg, inner) if matches!(inner.kind, ExprKind::Integer(_)) => {
                let ExprKind::Integer(lit) = &inner.kind else { unreachable!() };
                self.int_lit(&ty, lit, true)
            }
            ExprKind::Unary(UnaryOp::Neg, inner) if matches!(inner.kind, ExprKind::Float(_)) => {
                let ExprKind::Float(f) = &inner.kind else { unreachable!() };
                self.float_lit(&ty, &f.decimal, true)
            }
            ExprKind::Move(inner) => self.value(inner, later),
            ExprKind::Field(base, _) if let Some(n) = self.extent(e) => {
                // Resolve the array place once, with its index effects and checks, but never read,
                // copy or scan its elements: the extent is the constant count of its type (§10.3).
                let plan = self.plan(base);
                self.resolve(&plan);
                names::int_const("usize", i128::from(n)).unwrap()
            }
            ExprKind::Name(_) | ExprKind::Field(..) | ExprKind::Index(..) => {
                let plan = self.plan(e);
                let lv = self.resolve(&plan);
                let lv = match &self.carried_read {
                    Some((read, temp)) if *read == e as *const Expr as usize => format!("({temp}forward ? {temp} : {lv})"),
                    _ => lv,
                };
                let v = self.read(lv, &ty, later || !plan.drops.is_empty());
                for (t, tty) in &plan.drops {
                    let stmt = self.ct().drop_stmt(tty, t);
                    self.line(&stmt);
                }
                v
            }
            ExprKind::Call(q, args) => match self.call(e, &zorn_ir::qname(q), args, later, None) {
                Some(v) => v,
                None => { self.prog.fail("a void call used as a value".into()); "0".into() }
            },
            ExprKind::Variant(_, v) if !self.ct().is_aggregate(&ty) => {
                let layout = self.ct().layout(&ty);
                let index = layout.variants.iter().position(|x| x == v).unwrap_or(0);
                names::int_const("u32", index as i128).unwrap()
            }
            ExprKind::Variant(..) | ExprKind::VariantPayload(..) | ExprKind::Struct { .. } | ExprKind::Array(_) | ExprKind::Repeat(..) | ExprKind::ContextRepeat(_) | ExprKind::Some(_) | ExprKind::None => {
                let t = self.decl_temp(&ty);
                self.build(e, &t);
                t
            }
            ExprKind::Cast { truncate, value, .. } => {
                let from = self.ty(value);
                let v = self.value(value, later);
                let expr = self.cast(&from, &ty, &v, *truncate, &e.span);
                if expr == v { v } else { self.let_temp(&ty, &expr) }
            }
            ExprKind::Unary(op, inner) => {
                let v = self.value(inner, later);
                let expr = match op {
                    UnaryOp::Not => format!("!{v}"),
                    UnaryOp::Neg if names::is_float(&ty) => format!("-({v})"),
                    UnaryOp::Neg => {
                        let site = self.site(&e.span);
                        format!("zorn_neg_{}(ctx, {v}, {site}u)", self.tag(&ty))
                    }
                    UnaryOp::BitNot => format!("zorn_not_{}({v})", self.tag(&ty)),
                };
                self.let_temp(&ty, &expr)
            }
            ExprKind::Binary(op @ (BinaryOp::And | BinaryOp::Or), l, r) => {
                if *op == BinaryOp::Or && let Some(v) = self.integer_membership(e) { return v; }
                let a = self.value(l, later || mutates(r));
                let t = self.let_temp("bool", &a);
                let test = if *op == BinaryOp::And { t.clone() } else { format!("!{t}") };
                self.open(&format!("if ({test}) {{"));
                let b = self.value(r, later);
                self.line(&format!("{t} = {b};"));
                self.close("}");
                t
            }
            ExprKind::Binary(op, l, r) => {
                let operand = self.ty(l);
                let a = self.value(l, later || mutates(r));
                let b = self.value(r, later);
                let site = if traps(*op, &operand) { self.site(&e.span) } else { 0 };
                let expr = self.binary_op(*op, &operand, &a, &b, site);
                self.let_temp(&ty, &expr)
            }
            ExprKind::Migrate(inner) => {
                let t = self.decl_temp(&ty);
                self.migrate_into(e, inner, &t);
                t
            }
        }
    }

    fn slot(&self, e: &Expr) -> Option<usize> { self.prog.slots.get(&(e as *const Expr as usize)).copied() }

    /// `migrate(in p)`: the place is resolved, then converted by its plan entry into `dest`.
    fn migrate_into(&mut self, e: &Expr, inner: &Expr, dest: &str) {
        let n = self.migration.and_then(|m| m.conversions.get(&self.slot(e)?).copied());
        let Some(n) = n else { self.prog.fail("migrate(…) without a planned conversion".into()); return };
        let plan = self.plan(inner);
        let lv = self.resolve(&plan);
        self.line(&format!("{}(ctx, &({lv}), &({dest}));", names::migration(n)));
    }

    /// Evaluates `e` into the fresh lvalue `dest`, building aggregates in place. `dest` must not be
    /// observable by the program until the value is complete (a new binding, a temporary, the
    /// result slot), so a trap part-way leaves no visible partial value.
    fn build(&mut self, e: &Expr, dest: &str) {
        let ty = self.ty(e);
        match &e.kind {
            ExprKind::Struct { fields, rest, .. } => {
                for (name, value) in fields { self.build(value, &format!("{dest}.{}", names::field(name))); }
                if let Some(rest) = rest {
                    // `..old`: every remaining field through the conversion of its type.
                    let filled = self.migration.and_then(|m| m.field_conversions.get(&self.slot(e)?).cloned());
                    let Some(filled) = filled else { self.prog.fail("..rest without planned conversions".into()); return };
                    let source = self.lookup(rest);
                    for (field, n) in filled {
                        let f = names::field(&field);
                        self.line(&format!("{}(ctx, &({}.{f}), &({dest}.{f}));", names::migration(n), source.lv));
                    }
                }
            }
            ExprKind::Array(items) => {
                for (i, item) in items.iter().enumerate() { self.build(item, &format!("{dest}.e[{i}]")); }
            }
            // The count of `[e; _]` is the extent of its checked concrete array type.
            ExprKind::Repeat(item, _) | ExprKind::ContextRepeat(item) => {
                let v = self.value(item, false);
                self.repeat_into(dest, &v, &ty, e);
            }
            ExprKind::Some(inner) => {
                self.line(&format!("{dest}.tag = 1;"));
                self.build(inner, &format!("{dest}.value"));
            }
            // A payload enum: zeroed, so inactive payload bytes are deterministic, then the payload
            // of the variant is built in place and the tag written (DESIGN.md §10.6.3).
            ExprKind::Variant(_, v) if self.ct().is_aggregate(&ty) => {
                let (index, _) = self.ct().variant(&ty, v);
                let c = self.c_ty(&ty);
                self.line(&format!("{dest} = ({c}){{0}};"));
                self.line(&format!("{dest}.tag = {};", names::int_const("u32", i128::from(index)).unwrap()));
            }
            ExprKind::VariantPayload(_, v, inner) => {
                let (index, _) = self.ct().variant(&ty, v);
                let c = self.c_ty(&ty);
                self.line(&format!("{dest} = ({c}){{0}};"));
                self.build(inner, &format!("{dest}.payload.v{index}"));
                self.line(&format!("{dest}.tag = {};", names::int_const("u32", i128::from(index)).unwrap()));
            }
            ExprKind::None => {
                let c = self.c_ty(&ty);
                self.line(&format!("{dest} = ({c}){{0}};"));
            }
            ExprKind::Migrate(inner) => self.migrate_into(e, inner, dest),
            ExprKind::Call(q, args) if self.ct().is_aggregate(&ty) => {
                // Calls build into `dest`; built-ins that produce a value elsewhere are copied.
                if let Some(r) = self.call(e, &zorn_ir::qname(q), args, false, Some(dest)) && r != dest {
                    self.line(&format!("{dest} = {r};"));
                }
            }
            _ => {
                let v = self.value(e, false);
                self.line(&format!("{dest} = {v};"));
            }
        }
    }

    fn repeat_into(&mut self, dest: &str, value: &str, ty: &str, e: &Expr) {
        let count = self.ct().layout(ty).count.unwrap();
        let literal = match &e.kind {
            ExprKind::Repeat(item, _) | ExprKind::ContextRepeat(item) => scalar_literal(item),
            _ => false,
        };
        if literal && count <= 32 && count != 0 {
            // A small literal has no effects or traps and can be copied as one constant C value.
            // Its chunk still polls, unless the immediately preceding function entry already did.
            let entry_poll = self.entry_repeat.take() == Some(e as *const Expr as usize);
            if !entry_poll {
                let site = self.site(&e.span);
                self.line(&format!("zorn_safepoint(ctx, {site}u);"));
                self.line("/* zorn_constant_repeat_chunk */");
            }
            let c = self.c_ty(ty);
            let values = std::iter::repeat_n(value, count as usize).collect::<Vec<_>>().join(", ");
            self.line(&format!("{dest} = ({c}){{ .e = {{ {values} }} }};"));
            return;
        }
        let i = self.let_temp("usize", "0u");
        let h = format!("{count}u");
        let site = self.site(&e.span);
        let label = if count <= STRIP_ITERS { self.short_open(site, "usize", &i, &h, false, None, None) }
            else { self.strip_open(site, "usize", "usize", &i, &h, false, None) };
        self.line(&format!("{dest}.e[{i}] = {value};"));
        self.counted_close(label);
    }

    /// Long disjunctions of literal equalities on one scalar have no effects to short-circuit.
    /// A collision-free bucket selects one candidate; full equality still rejects every nonmember.
    fn integer_membership(&mut self, e: &Expr) -> Option<String> {
        let mut left = e;
        for _ in 1..8 {
            let ExprKind::Binary(BinaryOp::Or, l, _) = &left.kind else { return None };
            left = l;
        }
        let mut keys = Vec::new();
        let mut name = None;
        let mut tree = e;
        loop {
            let (next, term) = match &tree.kind {
                ExprKind::Binary(BinaryOp::Or, l, r) => (Some(l.as_ref()), r.as_ref()),
                _ => (None, tree),
            };
            let ExprKind::Binary(BinaryOp::Eq, v, k) = &term.kind else { return None };
            let ExprKind::Name(n) = &v.kind else { return None };
            if name.replace(n).is_some_and(|prev| prev != n) || keys.len() == 32 { return None; }
            keys.push(const_int(k)?);
            match next { Some(t) => tree = t, None => break }
        }
        keys.sort_unstable();
        keys.dedup();
        if keys.len() < 8 || keys.last()? - keys[0] < 64 { return None; } // Dense sets already compile to bit tests.
        let b = self.try_lookup(name?)?;
        names::int_tag(&b.ty)?;

        let slots = (4 * keys.len()).next_power_of_two();
        let bits = slots.ilog2();
        let bucket = |k: i128, m, width| {
            let product = (k as u64).wrapping_mul(m) & (u64::MAX >> (64 - width));
            (product >> (width - bits)) as usize
        };
        let (width, mul) = [(32u32, 0x9e3779b9u64), (64, 0x9e3779b97f4a7c15)].into_iter().find_map(|(width, magic)| {
            let mask = u64::MAX >> (64 - width);
            (1..=32u64).map(|i| (i.wrapping_mul(magic) | 1) & mask).find(|&m| {
                let mut used = 0u128;
                keys.iter().all(|&k| {
                    let bit = 1u128 << bucket(k, m, width);
                    let free = used & bit == 0;
                    used |= bit;
                    free
                })
            }).map(|m| (width, m))
        })?;
        let mut table = vec![keys[0]; slots];
        for k in keys { table[bucket(k, mul, width)] = k; }
        let items: Option<Vec<_>> = table.into_iter().map(|k| names::int_const(&b.ty, k)).collect();
        let t = self.temp();
        self.line(&format!("static const {} {t}[{slots}] = {{ {} }};", self.c_ty(&b.ty), items?.join(", ")));
        let key = self.let_temp(&b.ty, &b.lv);
        let from = if names::is_signed(&b.ty) { "i64" } else { "u64" };
        let low = format!("zorn_trunc_{from}_to_u{width}({key})");
        let shift = width - bits;
        let hash = format!("zorn_shr_u{width}(ctx, zorn_wrapping_mul_u{width}({low}, UINT{width}_C({mul})), {shift}u, 0u)");
        Some(self.let_temp("bool", &format!("({key} == {t}[zorn_index(ctx, {hash}, {slots}u, 0u)])")))
    }

    fn tag(&mut self, ty: &str) -> &'static str {
        match names::int_tag(ty) {
            Some(t) => t,
            None => { self.prog.fail(format!("integer operation on {ty}")); "i64" }
        }
    }

    fn int_lit(&mut self, ty: &str, lit: &IntegerLiteral, negate: bool) -> String {
        let parsed = integer_value(lit);
        if names::is_float(ty) {
            // An integer literal never has a float type; be safe anyway.
            self.prog.fail(format!("integer literal of type {ty}"));
            return "0".into();
        }
        match parsed.map(|v| if negate { -v } else { v }).and_then(|v| names::int_const(ty, v)) {
            Some(c) => c,
            None => { self.prog.fail(format!("literal {} does not fit {ty}", lit.digits)); "0".into() }
        }
    }

    fn float_lit(&mut self, ty: &str, decimal: &str, negate: bool) -> String {
        let text = if negate { format!("-{decimal}") } else { decimal.to_string() };
        match ty {
            "f32" => match text.parse::<f32>() { Ok(v) if v.is_finite() => names::float_const(f64::from(v), true), _ => { self.prog.fail(format!("bad f32 literal {text}")); "0.0f".into() } },
            _ => match text.parse::<f64>() { Ok(v) if v.is_finite() => names::float_const(v, false), _ => { self.prog.fail(format!("bad f64 literal {text}")); "0.0".into() } },
        }
    }

    fn binary_op(&mut self, op: BinaryOp, ty: &str, a: &str, b: &str, site: u32) -> String {
        use BinaryOp::*;
        if let Some(rel) = relation(op) {
            if self.ct().try_layout(ty).is_some_and(|t| t.kind == "handle") {
                let eq = format!("({a}.index == {b}.index && {a}.gen == {b}.gen)");
                return if op == Eq { eq } else { format!("!{eq}") };
            }
            return format!("({a} {rel} {b})");
        }
        if names::is_float(ty) {
            let o = match op { Add => "+", Sub => "-", Mul => "*", Div => "/", _ => { self.prog.fail(format!("float operator {op:?}")); "+" } };
            return format!("({a} {o} {b})");
        }
        let tag = self.tag(ty);
        match op {
            Add => format!("zorn_add_{tag}(ctx, {a}, {b}, {site}u)"),
            Sub => format!("zorn_sub_{tag}(ctx, {a}, {b}, {site}u)"),
            Mul => format!("zorn_mul_{tag}(ctx, {a}, {b}, {site}u)"),
            Div => format!("zorn_div_{tag}(ctx, {a}, {b}, {site}u)"),
            Rem => format!("zorn_rem_{tag}(ctx, {a}, {b}, {site}u)"),
            BitAnd => format!("zorn_and_{tag}({a}, {b})"),
            BitOr => format!("zorn_or_{tag}({a}, {b})"),
            BitXor => format!("zorn_xor_{tag}({a}, {b})"),
            Shl => format!("zorn_shl_{tag}(ctx, {a}, {b}, {site}u)"),
            Shr => format!("zorn_shr_{tag}(ctx, {a}, {b}, {site}u)"),
            _ => { self.prog.fail(format!("operator {op:?}")); "0".into() }
        }
    }

    /// The C expression converting `v` of type `from` to `to` (§4.8). Narrower integer arguments
    /// are widened by the helper's parameter type, which preserves every value.
    fn cast(&mut self, from: &str, to: &str, v: &str, truncate: bool, span: &Span) -> String {
        if from == to { return v.into(); }
        let from_layout = self.ct().try_layout(from).map(|t| t.kind.clone()).unwrap_or_default();
        let to_layout = self.ct().try_layout(to).map(|t| t.kind.clone()).unwrap_or_default();
        let wide = |t: &str| if names::is_signed(t) { "i64" } else { "u64" };
        if truncate {
            return match names::int_tag(to) {
                Some(tag) => format!("zorn_trunc_{}_to_{tag}({v})", wide(from)),
                None => { self.prog.fail(format!("truncate to {to}")); v.into() }
            };
        }
        if from_layout == "enum" { return format!("zorn_cast_enum_to_u32({v})"); }
        if to_layout == "enum" {
            let count = self.ct().layout(to).variants.len();
            let site = self.site(span);
            return format!("zorn_cast_u32_to_enum(ctx, {v}, {count}u, {site}u)");
        }
        if from == "bool" { return format!("zorn_cast_bool_to_{}({v})", self.tag(to)); }
        match (names::is_float(from), names::is_float(to)) {
            (true, true) => format!("zorn_cast_{from}_to_{to}({v})"),
            (false, true) => format!("zorn_cast_{}_to_{to}({v})", wide(from)),
            (true, false) => { let site = self.site(span); format!("zorn_cast_{from}_to_{}(ctx, {v}, {site}u)", self.tag(to)) }
            (false, false) => { let site = self.site(span); format!("zorn_cast_{}_to_{}(ctx, {v}, {site}u)", wide(from), self.tag(to)) }
        }
    }

    // ----- calls -------------------------------------------------------------------------------

    /// Lowers a call. Argument expressions are evaluated left to right (including the index
    /// expressions of `in` / `inout` places); the borrowed places are resolved afterwards,
    /// immediately before control transfers (§4.7). Returns the result, if any.
    fn call(&mut self, e: &Expr, name: &str, args: &[Arg], later: bool, dest: Option<&str>) -> Option<String> {
        if !name.contains('.') && BUILTINS.contains(&name) {
            let result = self.builtin(e, name, args, later, dest);
            self.forget_slots();
            return result;
        }
        let Some(callee) = self.prog.callees.get(name).cloned() else {
            self.prog.fail(format!("unknown callee {name}"));
            return None;
        };
        let ct = self.ct();
        let mut vals = Vec::with_capacity(args.len());
        for (i, (arg, (mode, pty))) in args.iter().zip(&callee.params).enumerate() {
            let later_i = later || args[i + 1..].iter().any(|a| mutates(&a.value));
            vals.push(match mode {
                Mode::Value | Mode::Move => ArgVal::Value(self.value(&arg.value, later_i)),
                Mode::In if pty == "str" && self.ty(&arg.value) == zorn_ir::STRING => {
                    let (plan, owned) = self.builtin_receiver(&arg.value, zorn_ir::STRING);
                    ArgVal::View(plan, owned)
                }
                Mode::In if pty == "str" => ArgVal::Value(self.value(&arg.value, later_i)),
                Mode::In | Mode::InOut if is_place(&arg.value) => ArgVal::Place(self.plan(&arg.value), *mode, pty.clone()),
                _ if ct.is_aggregate(pty) => {
                    let t = self.decl_temp(pty);
                    self.build(&arg.value, &t);
                    ArgVal::InTemp(t, pty.clone())
                }
                _ => ArgVal::Value(self.value(&arg.value, later_i)),
            });
        }
        let mut c_args = vec!["ctx".to_string()];
        let mut owned_temps = Vec::new();
        for v in &vals {
            c_args.push(match v {
                ArgVal::Value(v) => v.clone(),
                ArgVal::Place(plan, mode, ty) => {
                    let mut lv = self.resolve(plan);
                    if callee.import.is_none() && *mode == Mode::In && ty == "Bytes"
                        && let Some((_, snap)) = self.seq_snaps.iter().rev().find(|(base, _)| *base == lv) {
                        lv.clone_from(snap);
                    }
                    if *mode == Mode::InOut || ct.is_aggregate(ty) { format!("&({lv})") } else { lv }
                }
                ArgVal::InTemp(t, ty) => {
                    if !ct.is_copy(ty) { owned_temps.push((t.clone(), ty.clone())); }
                    format!("&{t}")
                }
                ArgVal::View(plan, owned) => {
                    let lv = self.resolve(plan);
                    if let Some(t) = owned { owned_temps.push((t.clone(), zorn_ir::STRING.into())); }
                    format!("zorn_string_view(&({lv}))")
                }
            });
        }
        let ret = callee.ret.as_deref();
        let aggregate = ret.is_some_and(|r| ct.is_aggregate(r));
        let mut result = None;
        if aggregate {
            let d = match dest { Some(d) => d.to_string(), None => self.decl_temp(ret.unwrap()) };
            c_args.insert(1, format!("&({d})"));
            result = Some(d);
        }
        let target = match callee.import {
            Some(slot) => {
                let params: Vec<String> = std::iter::once("zorn_ctx_t *".to_string())
                    .chain(callee.params.iter().map(|(m, t)| Self::c_param(ct, *m, t, "").trim_end().to_string()))
                    .collect();
                format!("(({} (*)({}))ctx->imports[{slot}])", Self::c_return(ct, ret), params.join(", "))
            }
            None => callee.c_name.clone(),
        };
        let call = format!("{target}({})", c_args.join(", "));
        match ret {
            Some(r) if !aggregate => result = Some(self.let_temp(r, &call)),
            _ => self.line(&format!("{call};")),
        }
        for (t, ty) in owned_temps {
            let stmt = ct.drop_stmt(&ty, &t);
            self.line(&stmt);
        }
        self.forget_slots();
        result
    }

    /// Plan a built-in receiver; read-only borrows may hold an owned temporary.
    fn builtin_receiver(&mut self, e: &Expr, ty: &str) -> (Plan, Option<String>) {
        if is_place(e) {
            (self.plan(e), None)
        } else {
            let t = self.decl_temp(ty);
            self.build(e, &t);
            (Plan { root: t.clone(), projs: Vec::new(), drops: Vec::new() }, Some(t))
        }
    }

    /// Evaluate arguments left to right, then resolve borrowed places immediately before the call
    /// (DESIGN.md §§4.7, 10.6.18).
    fn string_builtin(&mut self, e: &Expr, name: &str, args: &[Arg], later: bool, dest: Option<&str>) -> Option<String> {
        let ty = self.ty(e);
        let ct = self.ct();
        let arg_later = |i: usize| later || args[i + 1..].iter().any(|a| mutates(&a.value));
        if matches!(name, "string_new" | "string_from") {
            let lit = (name == "string_from").then(|| self.value(&args[0].value, later));
            let d = match dest { Some(d) => d.to_string(), None => self.decl_temp(&ty) };
            self.line(&format!("{d} = (zorn_bytes_t){{0}};"));
            if let Some(lit) = lit {
                let site = self.site(&e.span);
                self.line(&format!("zorn_string_push_str(ctx, &({d}), {lit}, {site}u);"));
            }
            return Some(d);
        }
        let mut plans = Vec::new();
        let mut a = Vec::with_capacity(args.len());
        for (i, arg) in args.iter().enumerate() {
            if arg.mode == Mode::Value {
                a.push(self.value(&arg.value, arg_later(i)));
            } else {
                let ty = self.ty(&arg.value);
                let (plan, owned) = self.builtin_receiver(&arg.value, &ty);
                plans.push((i, plan, owned.map(|t| ct.drop_stmt(&ty, &t))));
                a.push(String::new());
            }
        }
        for (i, plan, _) in &plans {
            a[*i] = format!("&({})", self.resolve(plan));
        }
        let site = self.site(&e.span);
        let result = match name {
            "string_len" => Some(self.let_temp("usize", &format!("zorn_string_len({})", a[0]))),
            "string_char_count" => Some(self.let_temp("usize", &format!("zorn_string_char_count(ctx, {}, {site}u)", a[0]))),
            "string_eq" => Some(self.let_temp("bool", &format!("zorn_string_eq(ctx, {}, {}, {site}u)", a[0], a[1]))),
            "string_cmp" => Some(self.let_temp("i32", &format!("zorn_string_cmp(ctx, {}, {}, {site}u)", a[0], a[1]))),
            "string_byte" => Some(self.let_temp("u8", &format!("zorn_string_byte(ctx, {}, {}, {site}u)", a[0], a[1]))),
            "string_char_at" => Some(self.let_temp("u32", &format!("zorn_string_char_at(ctx, {}, {}, {site}u)", a[0], a[1]))),
            "string_next" => Some(self.let_temp("usize", &format!("zorn_string_next(ctx, {}, {}, {site}u)", a[0], a[1]))),
            "string_push_utf8" => Some(self.let_temp("bool", &format!("zorn_string_push_utf8(ctx, {}, {}, {site}u)", a[0], a[1]))),
            "string_push_utf8_lossy" => Some(self.let_temp("usize", &format!("zorn_string_push_utf8_lossy(ctx, {}, {}, {site}u)", a[0], a[1]))),
            "string_clear" => { self.line(&format!("zorn_string_clear({});", a[0])); None }
            "string_push_str" | "string_append" | "string_push_char" => {
                self.line(&format!("zorn_{name}(ctx, {}, {}, {site}u);", a[0], a[1]));
                None
            }
            "string_slice" | "string_to_bytes" => {
                let d = match dest { Some(d) => d.to_string(), None => self.decl_temp(&ty) };
                let extra = if name == "string_slice" { format!("{}, {}, ", a[1], a[2]) } else { String::new() };
                self.line(&format!("zorn_{name}(ctx, {}, {extra}&({d}), {site}u);", a[0]));
                Some(d)
            }
            "string_find" => {
                let d = match dest { Some(d) => d.to_string(), None => self.decl_temp(&ty) };
                let at = self.let_temp("usize", "0");
                self.line(&format!("{d}.tag = zorn_string_find(ctx, {}, {}, {}, &{at}, {site}u) ? 1 : 0;", a[0], a[1], a[2]));
                self.line(&format!("{d}.value = {at};"));
                Some(d)
            }
            _ => { self.prog.fail(format!("unknown built-in {name}")); None }
        };
        for (_, _, drop) in plans {
            if let Some(stmt) = drop { self.line(&stmt); }
        }
        result
    }

    fn builtin(&mut self, e: &Expr, name: &str, args: &[Arg], later: bool, dest: Option<&str>) -> Option<String> {
        let ty = self.ty(e);
        let ct = self.ct();
        let arg_later = |i: usize| later || args[i + 1..].iter().any(|a| mutates(&a.value));
        match name {
            "arena_new" => {
                let d = match dest { Some(d) => d.to_string(), None => self.decl_temp(&ty) };
                let elem = ct.layout(ct.elem(&ty));
                self.line(&format!("ctx->api->arena_init(ctx, &({d}), {}u, {}u);", elem.size, elem.align));
                Some(d)
            }
            "arena_alloc" | "arena_free" | "arena_contains" | "arena_get" | "arena_len" => {
                let arena_ty = self.ty(&args[0].value);
                let elem = ct.elem(&arena_ty).to_string();
                let (plan, owned) = self.builtin_receiver(&args[0].value, &arena_ty);
                let second = if name == "arena_alloc" {
                    // The element must be addressable for the host call.
                    if ct.is_aggregate(&elem) {
                        let t = self.decl_temp(&elem);
                        self.build(&args[1].value, &t);
                        Some(t)
                    } else {
                        let v = self.value(&args[1].value, false);
                        Some(self.let_temp(&elem, &v))
                    }
                } else if args.len() > 1 {
                    Some(self.value(&args[1].value, arg_later(1)))
                } else { None };
                let lv = self.resolve(&plan);
                let result = match name {
                    "arena_alloc" => {
                        let site = self.site(&e.span);
                        let size = ct.layout(&elem).size;
                        self.let_temp(&ty, &format!("ctx->api->arena_alloc(ctx, &({lv}), &{}, {size}u, {site}u)", second.unwrap()))
                    }
                    "arena_free" => self.let_temp("bool", &format!("ctx->api->arena_free(ctx, &({lv}), {})", second.unwrap())),
                    "arena_contains" => self.let_temp("bool", &format!("zorn_arena_live(&({lv}), {})", second.unwrap())),
                    "arena_len" => self.let_temp("usize", &format!("({lv}).len")),
                    _ => {
                        let h = second.unwrap();
                        let t = match dest { Some(d) => d.to_string(), None => self.decl_temp(&ty) };
                        let c = self.c_ty(&ty);
                        let ce = self.c_ty(&elem);
                        self.line(&format!("{t} = ({c}){{0}};"));
                        self.open(&format!("if (zorn_arena_live(&({lv}), {h})) {{"));
                        self.line(&format!("{t}.tag = 1;"));
                        self.line(&format!("{t}.value = *(const {ce} *)zorn_arena_slot(&({lv}), {h}.index);"));
                        self.close("}");
                        t
                    }
                };
                if let Some(t) = owned {
                    let stmt = ct.drop_stmt(&arena_ty, &t);
                    self.line(&stmt);
                }
                Some(result)
            }
            "bytes_new" | "seq_new" => {
                let d = match dest { Some(d) => d.to_string(), None => self.decl_temp(&ty) };
                self.line(&format!("{d} = ({}){{0}};", ct.c(&ty)));
                Some(d)
            }
            "arg" => {
                // A copy of program argument i through the `args` imports (§10.6.5).
                let i = self.value(&args[0].value, false);
                let slot = |lower: &mut Self, import: &str| match lower.prog.callees.get(import).and_then(|c| c.import) {
                    Some(slot) => format!("ctx->imports[{slot}]"),
                    None => { lower.prog.fail(format!("arg needs the import {import}")); "NULL".into() }
                };
                let (count, len, byte) = (slot(self, zorn_ir::ARG_COUNT_IMPORT), slot(self, zorn_ir::ARG_LEN_IMPORT),
                    slot(self, zorn_ir::ARG_BYTE_IMPORT));
                let d = match dest { Some(d) => d.to_string(), None => self.decl_temp(&ty) };
                let site = self.site(&e.span);
                self.line(&format!("zorn_arg_get(ctx, {count}, {len}, {byte}, {i}, &({d}), {site}u);"));
                Some(d)
            }
            "bytes_push" | "bytes_len" | "seq_len" | "bytes_get" | "bytes_set" | "bytes_clear" => {
                let bytes_ty = self.ty(&args[0].value);
                let (plan, owned) = self.builtin_receiver(&args[0].value, &bytes_ty);
                let rest: Vec<String> = (1..args.len()).map(|i| self.value(&args[i].value, arg_later(i))).collect();
                let mut lv = self.resolve(&plan);
                if matches!(name, "bytes_len" | "bytes_get")
                    && let Some((_, snap)) = self.seq_snaps.iter().rev().find(|(base, _)| *base == lv) {
                    lv.clone_from(snap);
                }
                let result = match name {
                    "bytes_len" | "seq_len" => Some(self.let_temp("usize", &format!("zorn_bytes_len(&({lv}))"))),
                    "bytes_clear" => { self.line(&format!("zorn_bytes_clear(&({lv}));")); None }
                    _ => {
                        let site = self.site(&e.span);
                        match name {
                            "bytes_push" => { self.line(&format!("zorn_bytes_push(ctx, &({lv}), {}, {site}u);", rest[0])); None }
                            "bytes_get" => Some(self.let_temp("u8", &format!("zorn_bytes_get(ctx, &({lv}), {}, {site}u)", rest[0]))),
                            _ => { self.line(&format!("zorn_bytes_set(ctx, &({lv}), {}, {}, {site}u);", rest[0], rest[1])); None }
                        }
                    }
                };
                if let Some(t) = owned {
                    let stmt = ct.drop_stmt(&bytes_ty, &t);
                    self.line(&stmt);
                }
                result
            }
            "seq_push" | "seq_get" | "seq_remove" => {
                let seq_ty = self.ty(&args[0].value);
                let (plan, owned) = self.builtin_receiver(&args[0].value, &seq_ty);
                // A pushed Copy aggregate may itself live in the buffer about to grow.
                let other = self.value(&args[1].value, name == "seq_push");
                let lv = self.resolve(&plan);
                let site = self.site(&e.span);
                let c = ct.c(ct.elem(&seq_ty));
                let result = match name {
                    "seq_push" => {
                        self.line(&format!("*({c} *)zorn_seq_append(ctx, &({lv}), sizeof({c}), {site}u) = {other};"));
                        None
                    }
                    "seq_get" => {
                        let get = format!("*(const {c} *)zorn_seq_at(ctx, &({lv}), {other}, sizeof({c}), {site}u)");
                        Some(match dest {
                            Some(d) => { self.line(&format!("{d} = {get};")); d.to_string() }
                            None => self.let_temp(&ty, &get),
                        })
                    }
                    _ => {
                        let d = match dest { Some(d) => d.to_string(), None => self.decl_temp(&ty) };
                        self.line(&format!("zorn_seq_remove(ctx, &({lv}), {other}, sizeof({c}), &({d}), {site}u);"));
                        Some(d)
                    }
                };
                if let Some(t) = owned {
                    self.line(&ct.drop_stmt(&seq_ty, &t));
                }
                result
            }
            n if n.starts_with("string_") => self.string_builtin(e, n, args, later, dest),
            "is_some" | "is_none" => {
                let o = self.value(&args[0].value, later);
                let rel = if name == "is_some" { "!=" } else { "==" };
                Some(self.let_temp("bool", &format!("({o}.tag {rel} 0)")))
            }
            "unwrap" => {
                let o = self.value(&args[0].value, later);
                let site = self.site(&e.span);
                self.line(&format!("if ({o}.tag == 0) zorn_trap(ctx, ZORN_TRAP_UNWRAP_NONE, {site}u);"));
                Some(self.read(format!("{o}.value"), &ty, true))
            }
            "unwrap_or" => {
                let o = self.value(&args[0].value, arg_later(0));
                let d = self.value(&args[1].value, later);
                Some(self.let_temp(&ty, &format!("{o}.tag != 0 ? {o}.value : {d}")))
            }
            "wrapping_add" | "wrapping_sub" | "wrapping_mul" => {
                let a = self.value(&args[0].value, arg_later(0));
                let b = self.value(&args[1].value, later);
                let tag = self.tag(&ty);
                Some(self.let_temp(&ty, &format!("zorn_{name}_{tag}({a}, {b})")))
            }
            "swap" => {
                let item = self.ty(&args[0].value);
                let p = self.plan(&args[0].value);
                let q = self.plan(&args[1].value);
                let lp = self.resolve(&p);
                let lq = self.resolve(&q);
                let t = self.let_temp(&item, &lp);
                self.line(&format!("{lp} = {lq};"));
                self.line(&format!("{lq} = {t};"));
                None
            }
            _ => { self.prog.fail(format!("unknown built-in {name}")); None }
        }
    }
}

pub const BUILTINS: &[&str] = &[
    "arena_new", "arena_alloc", "arena_free", "arena_contains", "arena_get", "arena_len", "is_some", "is_none",
    "unwrap", "unwrap_or", "wrapping_add", "wrapping_sub", "wrapping_mul", "swap",
    "bytes_new", "bytes_push", "bytes_len", "bytes_get", "bytes_set", "bytes_clear", "arg",
    "seq_new", "seq_push", "seq_len", "seq_get", "seq_remove",
    "string_new", "string_from", "string_len", "string_char_count", "string_byte", "string_char_at", "string_next",
    "string_push_str", "string_append", "string_push_char", "string_slice", "string_find", "string_eq", "string_cmp",
    "string_clear", "string_push_utf8", "string_push_utf8_lossy", "string_to_bytes",
];

pub fn is_place(e: &Expr) -> bool {
    match &e.kind { ExprKind::Name(_) => true, ExprKind::Field(b, _) | ExprKind::Index(b, _) => is_place(b), _ => false }
}

/// Whether evaluating `e` may change or release storage that an earlier, not yet copied lvalue
/// reads (there are no globals; imports do not touch cell state). A call with an `inout`
/// argument can write it. A `move` transfers ownership: the new owner (a callee, or a temporary
/// destroyed within the expression) can write, reallocate or destroy the moved value, and with
/// it the arena storage an earlier aggregate read may still point into (§§4.7, 5.2).
pub fn mutates(e: &Expr) -> bool {
    let mut found = false;
    zorn_ir::visit_exprs(e, |x| match &x.kind {
        ExprKind::Call(_, args) if args.iter().any(|a| a.mode == Mode::InOut) => found = true,
        ExprKind::Move(_) => found = true,
        _ => {}
    });
    found
}

/// A counted loop body whose chunks read sequence headers once (see `FnLower::chunk_body`).
struct ChunkBody<'b> {
    name: String,
    body: &'b Block,
    inner: Vec<Axis<'b>>,
    /// Sequence places `x.f.g` (a name and fields only) indexed in the body.
    seqs: Vec<&'b Expr>,
    /// Every element access of the body, all of which run without per-element checks once its
    /// chunk is proved.
    fast: Vec<Access<'b>>,
    /// The affine `usize` lets of the body.
    lets: Vec<LetCheck<'b>>,
}

struct Axis<'b> {
    stmt: &'b Stmt,
    name: &'b str,
    lo: &'b Expr,
    hi: &'b Expr,
    body: &'b Block,
}

struct NestDim {
    lo: String,
    hi: String,
    site: u32,
    short: bool,
    entry: bool,
}

/// A body let in scope: its name, value and whether it depends on the loop variable.
type ScopedLet<'b> = (String, &'b Expr, bool);
/// An affine let value with the lets in scope at its declaration.
type LetCheck<'b> = (&'b Expr, Vec<ScopedLet<'b>>);

/// `base[idx]` with a monotone affine `idx`, and the lets in scope at the access.
struct Access<'b> {
    index: &'b Expr,
    base: &'b Expr,
    idx: &'b Expr,
    lets: Vec<ScopedLet<'b>>,
    /// The access is the place of a store.
    write: bool,
}

/// The element storage of one sequence of a proved chunk.
struct Store {
    /// The header snapshot.
    snap: String,
    /// The C element type.
    elem: String,
    written: bool,
}

struct FastScan<'s, 'b> {
    var: &'s str,
    inner: &'s [&'s str],
    written: &'s [String],
    seqs: &'s [&'b Expr],
    accesses: Vec<Access<'b>>,
    lets: Vec<ScopedLet<'b>>,
    let_checks: Vec<LetCheck<'b>>,
    /// Lets of the body whose value is not affine.
    opaque: Vec<String>,
    ok: bool,
}

/// The names a body of lets, stores and `if` statements declares or writes; `None` for any other
/// statement.
fn collect_written(stmts: &[Stmt], out: &mut Vec<String>) -> Option<()> {
    for s in stmts {
        match &s.kind {
            StmtKind::Let { name, .. } => out.push(name.clone()),
            StmtKind::Assign { place, .. } => out.extend(place_root(place).map(str::to_string)),
            StmtKind::If { then, otherwise, .. } => {
                collect_written(&then.kind, out)?;
                match otherwise {
                    None => {}
                    Some(Else::Block(b)) => collect_written(&b.kind, out)?,
                    Some(Else::If(s)) => collect_written(std::slice::from_ref(s.as_ref()), out)?,
                }
            }
            _ => return None,
        }
    }
    Some(())
}

/// The names that a proved chunk body assigns as a whole: locals declared before the loop.
fn assigned_names(stmts: &[Stmt]) -> Vec<String> {
    let mut out = Vec::new();
    for s in stmts {
        match &s.kind {
            StmtKind::Assign { place, .. } => if let ExprKind::Name(n) = &place.kind { out.push(n.clone()); },
            StmtKind::If { then, otherwise, .. } => {
                out.extend(assigned_names(&then.kind));
                match otherwise {
                    None => {}
                    Some(Else::Block(b)) => out.extend(assigned_names(&b.kind)),
                    Some(Else::If(s)) => out.extend(assigned_names(std::slice::from_ref(s.as_ref()))),
                }
            }
            _ => {}
        }
    }
    out
}

/// Whether an affine tree depends on the loop variable `var`, directly or through a body let.
fn varies(e: &Expr, axes: &[(&str, String)], lets: &[ScopedLet<'_>]) -> bool {
    match &e.kind {
        ExprKind::Name(n) if axes.iter().any(|(var, _)| var == n) => true,
        ExprKind::Name(n) => lets.iter().rev().find(|(l, _, _)| l == n).is_some_and(|(_, _, v)| *v),
        ExprKind::Binary(_, l, r) => varies(l, axes, lets) || varies(r, axes, lets),
        _ => false,
    }
}

struct ArrayCarry { read: usize, temp: String, seed: String, update: String }

fn same_fields(a: &Expr, b: &Expr) -> bool {
    match (&a.kind, &b.kind) {
        (ExprKind::Name(x), ExprKind::Name(y)) => x == y,
        (ExprKind::Field(x, f), ExprKind::Field(y, g)) => f == g && same_fields(x, y),
        _ => false,
    }
}

/// A name followed by fields only: storage of the root, never of a sequence or arena element.
fn field_path(e: &Expr) -> bool {
    match &e.kind { ExprKind::Name(_) => true, ExprKind::Field(b, _) => field_path(b), _ => false }
}

/// No call, transfer, migration or aggregate construction: evaluating it reads and checks only.
fn pure_expr(e: &Expr) -> bool {
    let mut pure = true;
    zorn_ir::visit_exprs(e, |x| match &x.kind {
        ExprKind::Integer(_) | ExprKind::Float(_) | ExprKind::Bool(_) | ExprKind::Name(_) | ExprKind::Field(..)
        | ExprKind::Index(..) | ExprKind::Binary(..) | ExprKind::Unary(..) | ExprKind::Cast { .. } => {}
        _ => pure = false,
    });
    pure
}

/// Visits every expression of a statement of a pure body.
fn stmt_exprs<'b>(s: &'b Stmt, f: &mut impl FnMut(&'b Expr)) {
    let mut each = |e: &'b Expr| visit_all(e, f);
    match &s.kind {
        StmtKind::Let { value, .. } | StmtKind::Assert(value) => each(value),
        StmtKind::Assign { place, value, .. } => { each(place); each(value); }
        StmtKind::If { cond, then, otherwise } => {
            each(cond);
            for s in &then.kind { stmt_exprs(s, f); }
            match otherwise {
                Some(Else::If(s)) => stmt_exprs(s, f),
                Some(Else::Block(b)) => for s in &b.kind { stmt_exprs(s, f); },
                None => {}
            }
        }
        _ => {}
    }
}

fn visit_all<'b>(e: &'b Expr, f: &mut impl FnMut(&'b Expr)) {
    f(e);
    match &e.kind {
        ExprKind::Field(b, _) | ExprKind::Unary(_, b) => visit_all(b, f),
        ExprKind::Index(a, b) | ExprKind::Binary(_, a, b) => { visit_all(a, f); visit_all(b, f); }
        ExprKind::Cast { value, .. } => visit_all(value, f),
        _ => {}
    }
}

fn entry_bound(e: &Expr) -> bool {
    const_int(e).is_some() || matches!(e.kind, ExprKind::Name(_))
}

fn scalar_literal(e: &Expr) -> bool {
    match &e.kind {
        ExprKind::Integer(_) | ExprKind::Float(_) | ExprKind::Bool(_) => true,
        ExprKind::Unary(UnaryOp::Neg, inner) => matches!(inner.kind, ExprKind::Integer(_) | ExprKind::Float(_)),
        _ => false,
    }
}

/// A fresh aggregate is built left to right. Only its first member can immediately follow the
/// entry poll; later members follow stores, and therefore retain their own poll.
fn first_literal_repeat(e: &Expr) -> Option<usize> {
    match &e.kind {
        ExprKind::Repeat(item, _) | ExprKind::ContextRepeat(item) if scalar_literal(item) => {
            Some(e as *const Expr as usize)
        }
        ExprKind::Struct { fields, .. } => fields.first().and_then(|(_, value)| first_literal_repeat(value)),
        ExprKind::Array(items) => items.first().and_then(first_literal_repeat),
        _ => None,
    }
}

struct MonotoneWhile<'a> {
    relation: BinaryOp,
    induction: &'a Expr,
    bound: &'a Expr,
    stride: &'a Expr,
}

/// Recognize a deliberately narrow counted-while shape. All control operands are scalar local
/// names or literals. The final statement is the only write to the induction variable; no earlier
/// statement can write the induction variable, bound or stride, transfer ownership, or pass an
/// `inout` argument.
/// Structured control flow falls back to ordinary while lowering.
fn monotone_while<'a>(cond: &'a Expr, body: &'a Block) -> Option<MonotoneWhile<'a>> {
    let ExprKind::Binary(relation, induction, bound) = &cond.kind else { return None };
    let update = match relation {
        BinaryOp::Lt | BinaryOp::Le => BinaryOp::Add,
        BinaryOp::Gt | BinaryOp::Ge => BinaryOp::Sub,
        _ => return None,
    };
    let ExprKind::Name(variable) = &induction.kind else { return None };
    let bound_name = match &bound.kind {
        ExprKind::Name(name) if name != variable => Some(name.as_str()),
        ExprKind::Integer(_) => None,
        _ => return None,
    };
    let (last, prefix) = body.kind.split_last()?;
    let StmtKind::Assign { place, op, value } = &last.kind else { return None };
    if !matches!(&place.kind, ExprKind::Name(name) if name == variable) { return None; }
    let stride = match op {
        AssignOp::Compound(op) if *op == update => value.as_ref(),
        AssignOp::Set => match &value.kind {
            ExprKind::Binary(op, left, right) if *op == update &&
                matches!(&left.kind, ExprKind::Name(name) if name == variable) => right.as_ref(),
            _ => return None,
        },
        _ => return None,
    };
    let stride_name = match &stride.kind {
        ExprKind::Name(name) if name != variable => Some(name.as_str()),
        ExprKind::Integer(lit) if integer_value(lit).is_some_and(|n| n > 0) => None,
        _ => return None,
    };
    let protected = [Some(variable.as_str()), bound_name, stride_name];
    for stmt in prefix {
        match &stmt.kind {
            StmtKind::Let { name, value, .. } if !protected.contains(&Some(name.as_str())) && !mutates(value) => {},
            StmtKind::Assign { place, value, .. } if !mutates(place) && !mutates(value) => {
                if protected.contains(&Some(place_root(place)?)) { return None; }
            }
            StmtKind::Assert(value) if !mutates(value) => {},
            _ => return None,
        }
    }
    Some(MonotoneWhile { relation: *relation, induction, bound, stride })
}

fn place_root(e: &Expr) -> Option<&str> {
    match &e.kind {
        ExprKind::Name(name) => Some(name),
        ExprKind::Field(base, _) | ExprKind::Index(base, _) => place_root(base),
        _ => None,
    }
}

/// A saved Bytes extent and the following cursor loop can use the same checked descriptor.
/// Only simple field paths qualify: resolving the snapshot itself cannot trap or run user code.
fn byte_scan<'a>(stmt: &'a Stmt, rest: &[Stmt]) -> Option<(&'a Expr, usize)> {
    let StmtKind::Let { name, value, .. } = &stmt.kind else { return None };
    let ExprKind::Call(q, args) = &value.kind else { return None };
    if q.name != "bytes_len" || q.member.is_some() { return None; }
    let [arg] = args.as_slice() else { return None };
    let base = &arg.value;
    if !field_path(base) { return None; }
    let i = rest.iter().position(|s| !matches!(s.kind, StmtKind::Let { .. }))?;
    let StmtKind::While { cond, body } = &rest[i].kind else { return None };
    let mut guard = cond.as_ref();
    while let ExprKind::Binary(BinaryOp::And, left, _) = &guard.kind { guard = left; }
    let ExprKind::Binary(BinaryOp::Lt | BinaryOp::Le, _, limit) = &guard.kind else { return None };
    if !matches!(&limit.kind, ExprKind::Name(n) if n == name) { return None; }

    fn covers(place: &Expr, base: &Expr) -> bool {
        same_fields(place, base) || matches!(&base.kind, ExprKind::Field(parent, _) if covers(place, parent))
    }
    fn stores(s: &Stmt, base: &Expr) -> bool {
        let block = |b: &Block| b.kind.iter().any(|s| stores(s, base));
        match &s.kind {
            StmtKind::Assign { place, .. } => covers(place, base),
            StmtKind::While { body, .. } | StmtKind::For { body, .. } => block(body),
            StmtKind::Match { arms, .. } => arms.kind.iter().any(|a| block(&a.kind.1)),
            StmtKind::If { then, otherwise, .. } => block(then) || match otherwise {
                Some(Else::If(s)) => stores(s, base), Some(Else::Block(b)) => block(b), None => false,
            },
            _ => false,
        }
    }
    if body.kind.iter().any(|s| stores(s, base)) { return None; }
    let mut stable = true;
    let mut reads = false;
    let mut visit = |e: &Expr| match &e.kind {
        ExprKind::Call(q, args) => {
            stable &= !args.iter().any(|a| a.mode == Mode::InOut && covers(&a.value, base));
            reads |= q.name == "bytes_get" && q.member.is_none() && args.first().is_some_and(|a| same_fields(&a.value, base));
        }
        ExprKind::Move(p) if covers(p, base) => stable = false,
        ExprKind::Struct { rest: Some(n), .. } if Some(n.as_str()) == place_root(base) => stable = false,
        _ => {}
    };
    for s in &rest[..i] {
        if let StmtKind::Let { value, .. } = &s.kind { zorn_ir::visit_exprs(value, &mut visit); }
    }
    zorn_ir::visit_exprs(cond, &mut visit);
    zorn_ir::visit_block_exprs(body, visit);
    (stable && reads).then_some((base, i + 1))
}

fn byte_fill(body: &Block) -> Option<(&Expr, &str, &Expr)> {
    let [stmt] = body.kind.as_slice() else { return None };
    let StmtKind::Call(call) = &stmt.kind else { return None };
    let ExprKind::Call(q, args) = &call.kind else { return None };
    let [target, byte] = args.as_slice() else { return None };
    let ExprKind::Name(name) = &target.value.kind else { return None };
    if q.name != "bytes_push" || q.member.is_some() || target.mode != Mode::InOut
        || byte.mode != Mode::Value || !matches!(byte.value.kind, ExprKind::Integer(_)) {
        return None;
    }
    Some((call, name, &byte.value))
}

/// The value of an integer literal, possibly negated: the bounds of a range whose trip count is
/// known when the loop is generated.
fn const_int(e: &Expr) -> Option<i128> {
    match &e.kind {
        ExprKind::Integer(l) => integer_value(l),
        ExprKind::Unary(UnaryOp::Neg, inner) => match &inner.kind { ExprKind::Integer(l) => integer_value(l).map(|v| -v), _ => None },
        _ => None,
    }
}

fn integer_value(lit: &IntegerLiteral) -> Option<i128> {
    let radix = match lit.radix { Radix::Binary => 2, Radix::Decimal => 10, Radix::Hex => 16 };
    i128::from_str_radix(&lit.digits, radix).ok()
}

fn relation(op: BinaryOp) -> Option<&'static str> {
    use BinaryOp::*;
    Some(match op { Eq => "==", Ne => "!=", Lt => "<", Le => "<=", Gt => ">", Ge => ">=", _ => return None })
}

fn traps(op: BinaryOp, ty: &str) -> bool {
    use BinaryOp::*;
    !names::is_float(ty) && matches!(op, Add | Sub | Mul | Div | Rem | Shl | Shr)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_cut_at_a_char_boundary() {
        assert_eq!(truncate("abc".into(), 120), "abc");
        let long = "é".repeat(100);
        let cut = truncate(long, WHAT_LIMIT);
        assert_eq!(cut.len(), 120);
        assert!(cut.chars().all(|c| c == 'é'));
        let odd = format!("a{}", "é".repeat(100));
        assert_eq!(truncate(odd, WHAT_LIMIT).len(), 119);
    }
}
