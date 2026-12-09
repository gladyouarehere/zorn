//! The static verifier: types, ownership, second-class borrows, capabilities and the platform
//! contract of complete programs (DESIGN.md §4.7, §4.8, §5.1–5.5).
mod body;
mod borrow;
pub mod builtins;
mod caps;
mod consts;
pub mod diff;
mod migrate;
mod modules;
mod own;
mod patch;
mod platform;
mod reuse;
mod structure;
mod types;
mod unit;

use std::collections::{BTreeSet, HashMap};

use zorn_ir::{DropPlan, ProgramIr, TypeTable, qname, visit_block_exprs, visit_exprs};
use zorn_syntax::{
    Block, CellMemberKind, Diagnostic, Expr, FileKind, Item, ItemKind, Param, Signature, Span, Type, TypeKind,
    diag::{DiagCodeInfo, Severity},
};
use serde_json::json;

use body::{Body, Extra, FRAME_LIMIT, OldCtx};
pub use migrate::{CheckedBody, CheckedMigrate, MigrationPlan};
pub use patch::{Certified, PatchBase, PatchOutcome, ReuseReport, verify_patch, verify_patch_with};
pub use reuse::{Certificate, Certificates, CheckBase, CheckReport};
pub use platform::Platform;
pub use structure::check_structure;
use types::{Model, Ty};
pub use unit::{CheckedUnit, UnitKind, check_call_eval, check_eval, check_exec, check_parameterized_eval};

#[derive(Debug, Clone)]
pub struct Options {
    /// Report `W_` diagnostics in addition to errors.
    pub warnings: bool,
}

impl Default for Options {
    fn default() -> Self { Self { warnings: true } }
}

/// Verify a complete program and elaborate it: on success every expression type slot is
/// filled, inferred composite types are in `ir.types`, and `ir.drops` holds the destruction
/// schedule of every function. Diagnostics are in source order.
pub fn check_program(ir: &mut ProgramIr, platform: &Platform, options: &Options) -> Vec<Diagnostic> {
    check_program_with(ir, platform, options, None, false).0
}

/// `check_program`, reusing the certificates of a verified `base` (DESIGN.md §5.6, A90) and
/// certifying every unit that reports nothing. Diagnostics, elaboration and the type table are
/// exactly those of `check_program`. The certificates describe this program only if it has no
/// error.
pub fn check_program_reusing(ir: &mut ProgramIr, platform: &Platform, options: &Options, base: Option<&CheckBase>)
    -> (Vec<Diagnostic>, Certificates, CheckReport)
{
    check_program_with(ir, platform, options, base, true)
}

fn check_program_with(ir: &mut ProgramIr, platform: &Platform, options: &Options, base: Option<&CheckBase>, collect: bool)
    -> (Vec<Diagnostic>, Certificates, CheckReport)
{
    if !matches!(ir.ast.kind, FileKind::Program(_)) {
        let d = error("E_FILE_KIND", &ir.ast.span, "Expected a complete program, not a patch", json!({"expected":"program"}));
        return (vec![d], Certificates::default(), CheckReport::default());
    }
    let mut diagnostics = check_structure(ir);
    diagnostics.extend(modules::check_modules(ir));
    diagnostics.extend(check_capabilities(ir, platform));
    let snapshot = base.is_some().then(|| ir.types.clone());
    let (elaborated, certificates, report) = match elaborate(ir, options.warnings, base, collect) {
        Ok(result) => result,
        Err(Unusable) => {
            // A certificate's types could not be restored: discard all reuse and start again.
            ir.types = snapshot.expect("only reuse can fail");
            elaborate(ir, options.warnings, None, collect).unwrap_or_else(|_| unreachable!("checking without reuse cannot fail"))
        }
    };
    diagnostics.extend(elaborated);
    if !options.warnings { diagnostics.retain(|d| d.severity == Severity::Error); }
    diagnostics.sort_by_key(|d| d.span.start);
    (diagnostics, certificates, report)
}

/// Check the platform/effect contracts of a complete program, not its value types or borrows.
pub fn check_capabilities(ir: &ProgramIr, platform: &Platform) -> Vec<Diagnostic> {
    let FileKind::Program(items) = &ir.ast.kind else {
        return vec![error("E_FILE_KIND", &ir.ast.span, "Expected a complete program, not a patch", serde_json::json!({"expected":"program"}))];
    };
    let mut diagnostics = Vec::new();
    let run_once = zorn_ir::is_run_once(&ir.ast);
    for item in items {
        if let ItemKind::Extern(ext) = &item.kind {
            platform.check_extern(ext, item.diagnostic_span(), run_once, &mut diagnostics);
        }
    }
    caps::check(items, platform, &mut diagnostics);
    diagnostics.sort_by_key(|d| d.span.start);
    diagnostics
}

/// How a binding brought into scope by the caller may be used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    /// Like an `in` parameter: `state` in invariants and `eval` units.
    ReadOnly,
    /// Like an `inout` parameter: `state` in `exec` units.
    InOut,
}

/// A name the caller binds around a unit, such as `state`.
#[derive(Debug, Clone)]
pub struct Binding {
    pub name: String,
    /// Canonical spelling of a type of the checked program.
    pub ty: String,
    pub access: Access,
}

/// The base program of a `migrate` body. Without one, `Name#hash`, `..old` and `migrate(…)`
/// are `E_MIGRATE_ONLY_SYNTAX`.
///
/// Callers must run `zorn_ir::lower_migrate` on the declaration first and stop on its errors:
/// it reports `E_PATCH_HASH_MISMATCH` and `E_MIGRATE_UNKNOWN_TYPE`. Here a `Name#prefix` that
/// does not resolve against `old` is only poisoned, not reported.
pub struct MigrateContext<'a> {
    pub old: &'a ProgramIr,
    /// The read-only binding of the old value (`old`) and the name of its type in `old`.
    pub binding: String,
    pub from: String,
    /// Whether a conversion exists from a type of the base program to a type of the checked
    /// program, each given as its canonical spelling in its own program (§4.9 derivation).
    pub converts: &'a dyn Fn(&str, &str) -> bool,
}

/// A unit that must not have effects (§5.5), named by the diagnostic it reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Purity {
    /// `E_IMPURE_INVARIANT`.
    Invariant,
    /// `E_IMPURE_MIGRATE`.
    Migrate,
    /// `E_IMPURE_EVAL`.
    Eval,
}

/// What the calls of a unit may do. A call is an effect when its callee, a user function or
/// a platform import, declares a non-empty `caps` list, exactly as for program functions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effects {
    /// No effectful call at all; each one is reported with the unit's impurity code.
    Pure(Purity),
    /// Effects within these capabilities, such as an `exec` unit under the cell's ceiling (§8.6).
    /// Each call needing more is `E_CAP_MISSING` with the missing capabilities.
    Within(Vec<String>),
}

impl Default for Effects {
    /// Like a function without a `caps` clause (§5.5 "default pure"): no capabilities, and an
    /// effectful call is `E_CAP_MISSING`. Name the unit's kind with `Pure` for its own code.
    fn default() -> Self { Effects::Within(Vec::new()) }
}

/// Names and context around a unit checked against an already checked program.
#[derive(Default)]
pub struct Scope<'a> {
    pub bindings: Vec<Binding>,
    pub migrate: Option<MigrateContext<'a>>,
    pub effects: Effects,
}

/// The result of checking a body or expression in the context of a program.
#[derive(Debug, Clone, Default)]
pub struct UnitCheck {
    pub diagnostics: Vec<Diagnostic>,
    /// One slot per expression in `zorn_ir::visit_block_exprs` / `visit_exprs` order.
    pub expression_types: Vec<Option<String>>,
    /// The type of a checked expression, when it has one.
    pub ty: Option<String>,
    pub drops: DropPlan,
    /// Composite types inferred by the unit that the program's table lacks.
    pub new_types: TypeTable,
}

/// Check a function-like body (an `exec` unit, a `migrate` body, a single function) against an
/// already checked program. `ret` is the canonical spelling of the result type, `None` for void;
/// with a result every path must return (`E_MISSING_RETURN`, reported at the body).
/// The body's calls are judged against `scope.effects`. A `migrate` body needs
/// `zorn_ir::lower_migrate` first (see [`MigrateContext`]).
pub fn check_body(ir: &ProgramIr, name: &str, params: &[Param], ret: Option<&str>, body: &Block, scope: &Scope) -> UnitCheck {
    check_body_with(ir, name, params, ret, body, scope, None)
}

fn check_body_with(ir: &ProgramIr, name: &str, params: &[Param], ret: Option<&str>, body: &Block,
    scope: &Scope, conversion: Option<&body::Conversion<'_>>) -> UnitCheck
{
    check_body_return(ir, name, params, Return::Spelling(ret), body, scope, conversion)
}

enum Return<'a> {
    Spelling(Option<&'a str>),
    Copy(&'a Type),
}

fn check_body_return(ir: &ProgramIr, name: &str, params: &[Param], ret: Return<'_>, body: &Block,
    scope: &Scope, conversion: Option<&body::Conversion<'_>>) -> UnitCheck
{
    let mut slot_of = HashMap::new();
    visit_block_exprs(body, |e| { let n = slot_of.len(); slot_of.insert(e as *const Expr as usize, n); });
    let Setup { model, old, mut types, mut slots } = Setup::new(ir, slot_of.len(), scope);
    let params: Vec<_> = params.iter().map(|p| (p, p.ty.span.clone())).collect();
    let mut b = Body::new(&model, old.as_ref(), &mut types, &slot_of, &mut slots, true);
    b.conversion = conversion;
    let extras = extras(&mut b, scope, old.as_ref());
    let (ret_ty, ty) = match ret {
        Return::Spelling(ret) => (ret.map(|r| b.spelled(r)), None),
        Return::Copy(annotation) => {
            b.unit = true;
            let ty = b.copy_result(annotation);
            if ty.is_error() {
                let (diagnostics, drops) = b.finish();
                return UnitCheck::new(ir, diagnostics, slots, None, drops, types);
            }
            let spelling = ty.spelling();
            (Some(ty), Some(spelling))
        }
    };
    let requires_value = ret_ty.is_some();
    b.unit = true;
    let size = b.function(&extras, &params, ret_ty.unwrap_or(Ty::Void), body);
    let (mut diagnostics, drops) = b.finish();
    structure::check_flow(name, body, requires_value, &body.span, &mut diagnostics);
    caps::check_unit(program_items(ir), |f| visit_block_exprs(body, f), &scope.effects, &mut diagnostics);
    check_frame(name, &body.span, size, &mut diagnostics);
    UnitCheck::new(ir, diagnostics, slots, ty, drops, types)
}

fn check_frame(name: &str, span: &Span, size: u64, diagnostics: &mut Vec<Diagnostic>) {
    if size > FRAME_LIMIT {
        diagnostics.push(error("E_FRAME_TOO_LARGE", span, format!("{name} needs {size} bytes of parameters, locals and temporaries"),
            json!({"function": name, "size": size, "limit": FRAME_LIMIT})));
    }
}

/// Check one expression against an already checked program, such as an invariant or an `eval`.
/// Its calls are judged against `scope.effects`.
pub fn check_expr(ir: &ProgramIr, expr: &Expr, expected: Option<&str>, scope: &Scope) -> UnitCheck {
    let mut slot_of = HashMap::new();
    visit_exprs(expr, |e| { let n = slot_of.len(); slot_of.insert(e as *const Expr as usize, n); });
    let Setup { model, old, mut types, mut slots } = Setup::new(ir, slot_of.len(), scope);
    let mut b = Body::new(&model, old.as_ref(), &mut types, &slot_of, &mut slots, true);
    let extras = extras(&mut b, scope, old.as_ref());
    let expected = expected.map(|t| b.spelled(t));
    b.unit = true;
    let eval = scope.effects == Effects::Pure(Purity::Eval);
    let ty = b.expression(&extras, expr, expected.as_ref(), eval);
    let ty = (!ty.is_error() && ty != Ty::Void).then(|| ty.spelling());
    let size = if eval { b.frame_size() } else { 0 };
    let (mut diagnostics, drops) = b.finish();
    if eval { check_frame("eval", &expr.span, size, &mut diagnostics); }
    caps::check_unit(program_items(ir), |f| visit_exprs(expr, f), &scope.effects, &mut diagnostics);
    UnitCheck::new(ir, diagnostics, slots, ty, drops, types)
}

fn program_items(ir: &ProgramIr) -> &[Item] {
    match &ir.ast.kind { FileKind::Program(items) => items, _ => &[] }
}

struct Setup<'s> {
    model: Model,
    old: Option<OldCtx<'s>>,
    types: TypeTable,
    slots: Vec<Option<String>>,
}

impl<'s> Setup<'s> {
    fn new(ir: &ProgramIr, slots: usize, scope: &Scope<'s>) -> Self {
        let old = scope.migrate.as_ref().map(|m| OldCtx { model: Model::new(m.old, true), converts: m.converts });
        Setup { model: Model::new(ir, false), old, types: ir.types.clone(), slots: vec![None; slots] }
    }
}

fn extras(b: &mut Body<'_>, scope: &Scope, old: Option<&OldCtx>) -> Vec<Extra> {
    let mut extras: Vec<Extra> = scope.bindings.iter().map(|x| Extra {
        name: x.name.clone(), ty: b.spelled(&x.ty), mutable: x.access == Access::InOut,
    }).collect();
    if let (Some(m), Some(old)) = (&scope.migrate, old) {
        extras.push(Extra { name: m.binding.clone(), ty: old.model.named(&m.from), mutable: false });
    }
    extras
}

impl UnitCheck {
    fn new(ir: &ProgramIr, mut diagnostics: Vec<Diagnostic>, expression_types: Vec<Option<String>>, ty: Option<String>,
        drops: DropPlan, types: TypeTable) -> Self
    {
        diagnostics.sort_by_key(|d| d.span.start);
        let new_types = types.into_iter().filter(|(k, _)| !ir.types.contains_key(k)).collect();
        UnitCheck { diagnostics, expression_types, ty, drops, new_types }
    }
}

/// A certificate's interned types could not be restored after the type table changed.
struct Unusable;

fn elaborate(ir: &mut ProgramIr, warnings: bool, base: Option<&CheckBase>, collect: bool)
    -> Result<(Vec<Diagnostic>, Certificates, CheckReport), Unusable>
{
    let model = Model::new(ir, false);
    let ProgramIr { ast, types, expression_types, drops, .. } = ir;
    expression_types.fill(None);
    drops.clear();
    let mut certificates = Certificates { toolchain: zorn_ir::TOOLCHAIN.into(), warnings, units: Vec::new() };
    let mut report = CheckReport::default();
    let FileKind::Program(items) = &ast.kind else { return Ok((Vec::new(), certificates, report)) };
    let matcher = base.and_then(|base| reuse::Matcher::new(items, base, warnings));
    report.declarations_unchanged = matcher.is_some();
    let mut out = Vec::new();
    declarations(items, &mut out);
    let mut next = 0;
    let mut range = |count: usize| { next += count; next - count..next };
    for (index, item) in items.iter().enumerate() {
        match &item.kind {
            ItemKind::Function(f) => {
                let name = qname(&f.signature.name);
                let slots = range(count(|add| visit_block_exprs(&f.body, add)));
                report.units += 1;
                let certificate = matcher.as_ref().and_then(|m| m.find(item, 0));
                if let Some(plan) = reused(certificate, Some(&f.body), slots.clone(), types, expression_types)? {
                    certificates.units.extend(certificate.filter(|_| collect).map(|c| Certificate { item: index as u32, ..c.clone() }));
                    report.units_reused += 1;
                    drops.insert(name, plan);
                    continue;
                }
                report.units_checked += 1;
                let slot_of = unit_slots(slots.start, |add| visit_block_exprs(&f.body, add));
                let params: Vec<_> = f.signature.params.iter().enumerate()
                    .map(|(i, p)| (p, item.part(i).cloned().unwrap_or_else(|| p.ty.span.clone()))).collect();
                let ret = f.signature.ret.as_ref().map_or(Ty::Void, |t| model.resolve(t));
                let mut b = Body::new(&model, None, types, &slot_of, expression_types, warnings);
                if collect { b.interned = Some(BTreeSet::new()); }
                let size = b.function(&[], &params, ret, &f.body);
                let interned = b.interned.take();
                let (diagnostics, plan) = b.finish();
                let clean = diagnostics.is_empty() && size <= FRAME_LIMIT;
                out.extend(diagnostics);
                if size > FRAME_LIMIT {
                    out.push(error("E_FRAME_TOO_LARGE", item.diagnostic_span(),
                        format!("{name} needs {size} bytes of parameters, locals and temporaries; the limit is {FRAME_LIMIT}"),
                        json!({"function": name, "size": size, "limit": FRAME_LIMIT})));
                }
                if clean && let Some(interned) = interned {
                    certificates.units.extend(certify(index, 0, &expression_types[slots], interned, &plan, Some(&f.body)));
                }
                drops.insert(name, plan);
            }
            ItemKind::Main(block) => {
                // The main block is the body of a parameterless void function (DESIGN.md §10.6.1).
                let name = zorn_ir::MAIN_BLOCK;
                let slots = range(count(|add| visit_block_exprs(block, add)));
                report.units += 1;
                let certificate = matcher.as_ref().and_then(|m| m.find(item, 0));
                if let Some(plan) = reused(certificate, Some(block), slots.clone(), types, expression_types)? {
                    certificates.units.extend(certificate.filter(|_| collect).map(|c| Certificate { item: index as u32, ..c.clone() }));
                    report.units_reused += 1;
                    drops.insert(name.to_string(), plan);
                    continue;
                }
                report.units_checked += 1;
                let slot_of = unit_slots(slots.start, |add| visit_block_exprs(block, add));
                let mut b = Body::new(&model, None, types, &slot_of, expression_types, warnings);
                b.main = true;
                if collect { b.interned = Some(BTreeSet::new()); }
                let size = b.function(&[], &[], Ty::Void, block);
                let interned = b.interned.take();
                let (diagnostics, plan) = b.finish();
                let clean = diagnostics.is_empty() && size <= FRAME_LIMIT;
                out.extend(diagnostics);
                if size > FRAME_LIMIT {
                    out.push(error("E_FRAME_TOO_LARGE", &block.span,
                        format!("the main block needs {size} bytes of locals and temporaries; the limit is {FRAME_LIMIT}"),
                        json!({"function": name, "size": size, "limit": FRAME_LIMIT})));
                }
                if clean && let Some(interned) = interned {
                    certificates.units.extend(certify(index, 0, &expression_types[slots], interned, &plan, Some(block)));
                }
                drops.insert(name.to_string(), plan);
            }
            ItemKind::Cell { members, .. } => {
                let mut unit = 0;
                for member in members {
                    let CellMemberKind::Invariant(e) = &member.kind else { continue };
                    let slots = range(count(|add| visit_exprs(e, add)));
                    report.units += 1;
                    let certificate = matcher.as_ref().and_then(|m| m.find(item, unit));
                    if reused(certificate, None, slots.clone(), types, expression_types)?.is_some() {
                        certificates.units.extend(certificate.filter(|_| collect).map(|c| Certificate { item: index as u32, ..c.clone() }));
                        report.units_reused += 1;
                        unit += 1;
                        continue;
                    }
                    report.units_checked += 1;
                    let slot_of = unit_slots(slots.start, |add| visit_exprs(e, add));
                    let state = Extra { name: "state".into(), ty: model.state.clone().unwrap_or(Ty::Error), mutable: false };
                    let mut b = Body::new(&model, None, types, &slot_of, expression_types, warnings);
                    if collect { b.interned = Some(BTreeSet::new()); }
                    b.expression(&[state], e, Some(&Ty::BOOL), false);
                    let interned = b.interned.take();
                    let diagnostics = b.finish().0;
                    if diagnostics.is_empty() && let Some(interned) = interned {
                        certificates.units.extend(certify(index, unit, &expression_types[slots], interned, &DropPlan::default(), None));
                    }
                    out.extend(diagnostics);
                    unit += 1;
                }
            }
            _ => {}
        }
    }
    Ok((out, certificates, report))
}

fn count(visit: impl FnOnce(&mut dyn FnMut(&Expr))) -> usize {
    let mut n = 0;
    visit(&mut |_| n += 1);
    n
}

/// Expression slots of one unit in `zorn_ir` preorder, keyed by node address, from `first`.
fn unit_slots(first: usize, visit: impl FnOnce(&mut dyn FnMut(&Expr))) -> HashMap<usize, usize> {
    let mut map = HashMap::new();
    visit(&mut |e| { let n = first + map.len(); map.insert(e as *const Expr as usize, n); });
    map
}

fn has_drops(plan: &DropPlan) -> bool {
    !(plan.block_exits.is_empty() && plan.jumps.is_empty() && plan.assignments.is_empty() && plan.consumed.is_empty())
}

fn certify(item: usize, unit: u32, slots: &[Option<String>], interned: BTreeSet<String>, plan: &DropPlan, body: Option<&Block>)
    -> Option<Certificate>
{
    let anchors = body.filter(|_| has_drops(plan)).map(reuse::Anchors::of);
    Certificate::record(item, unit, slots, interned, plan, anchors.as_ref())
}

/// Apply a certificate to a unit: its slots, interned types and destruction schedule at the
/// current locations. `Ok(None)` leaves the unit to be checked; nothing has changed then.
fn reused(certificate: Option<&Certificate>, body: Option<&Block>, slots: std::ops::Range<usize>, types: &mut TypeTable,
    expression_types: &mut [Option<String>]) -> Result<Option<DropPlan>, Unusable>
{
    let Some(c) = certificate else { return Ok(None) };
    if c.slots.len() != slots.len() { return Ok(None); }
    let located = !(c.block_exits.is_empty() && c.jumps.is_empty() && c.assignments.is_empty() && c.consumed.is_empty());
    let anchors = body.filter(|_| located).map(reuse::Anchors::of);
    let (Some(plan), Some(interned)) = (c.plan(anchors.as_ref()), c.interned_types()) else { return Ok(None) };
    if !reuse::intern_all(types, &interned) { return Err(Unusable); }
    for (slot, ty) in expression_types[slots].iter_mut().zip(&c.slots) { *slot = Some(ty.clone()); }
    Ok(Some(plan))
}

fn declarations(items: &[Item], out: &mut Vec<Diagnostic>) {
    fn hashes(ty: &Type, out: &mut Vec<Diagnostic>) {
        match &ty.kind {
            TypeKind::Named(n) => if let Some(hash) = &n.hash {
                out.push(error("E_MIGRATE_ONLY_SYNTAX", &body::tail(&ty.span, hash.len() + 1),
                    format!("{}#{hash} names a type of the base program; it is only valid in a migrate block", n.name),
                    json!({"form": "old type", "name": n.name})));
            },
            TypeKind::Array(t, _) | TypeKind::Arena(t) | TypeKind::Seq(t) | TypeKind::Handle(t) | TypeKind::Option(t) => hashes(t, out),
            _ => {}
        }
    }
    let signature = |item: &Item, sig: &Signature, out: &mut Vec<Diagnostic>| {
        let name = qname(&sig.name);
        if sig.name.member.is_none() && (builtins::lookup(&name).is_some() || name == "handles") {
            out.push(error("E_RESERVED_NAME", item.diagnostic_span(), format!("{name} is a built-in name"), json!({"name": name})));
        }
        for p in &sig.params { hashes(&p.ty, out); }
        if let Some(ret) = &sig.ret { hashes(ret, out); }
    };
    for item in items {
        match &item.kind {
            ItemKind::Function(f) => signature(item, &f.signature, out),
            ItemKind::Extern(e) => signature(item, &e.signature, out),
            ItemKind::Struct(s) => for field in &s.fields { hashes(&field.kind.1, out); },
            ItemKind::Enum(e) => for variant in &e.variants {
                if let Some(payload) = variant.kind.payload() { hashes(payload, out); }
            },
            _ => {}
        }
    }
}

fn error(code: &'static str, span: &Span, message: impl Into<String>, details: serde_json::Value) -> Diagnostic {
    Diagnostic { code, severity: Severity::Error, span: span.clone(), message: message.into(), details, fixes: Vec::new() }
}

macro_rules! codes {
    ($(($code:ident, $title:literal, $explanation:literal, $example:literal, $fix:literal)),+ $(,)?) => {
        pub const DIAG_CODES: &[DiagCodeInfo] = &[$(DiagCodeInfo { code: stringify!($code), title: $title,
            explanation: $explanation, example: $example, fix_hint: $fix }),+];
    };
}
codes![
    (E_CELL_COUNT, "Wrong cell count", "A complete program declares exactly one cell, or none when it has top-level statements (a main block).", "fn answer() -> i64 { return 42; }", "Declare one cell and its required hooks, or write the program as top-level statements without a cell."),
    (E_MAIN_SPLIT, "Split main block", "Top-level statements form one contiguous main block; a declaration or project member boundary cannot separate them.", "println(\"a\");\nfn f() -> void {}\nprintln(\"b\");", "Move the declaration before or after all top-level statements."),
    (E_EXIT_OUTSIDE_MAIN, "exit outside the main block", "exit(code) ends a run-once program with an exit status; only the main block can call it, so a function, hook, invariant, migration or unit cannot end the process.", "fn fail() -> void { exit(1); }", "Return a status from the function and call exit in the main block."),
    (E_PRIVATE_ITEM, "Item not visible here", "A declaration of a module is visible outside that module only when it is pub, a public declaration exposes only public types of its module, and root declarations are never visible inside a module.", "fn text::helper() -> u64 { return 1; }\nprintln(u64_to_str(text::helper()));", "Declare the item pub in its library, or call a public function of the module instead."),
    (E_HOOK_SIG, "Invalid lifecycle hook contract", "The cell needs one root state and matching init and step functions; destroy is optional.", "fn c.step(in s: State, dt: f64) -> void {}", "Use the expected hook signature for the cell's state."),
    (E_MISSING_RETURN, "Missing return path", "A non-void function must return on every path; a loop may execute zero times.", "fn f(b: bool) -> i64 { if b { return 1; } }", "Return a value on the path that falls through."),
    (E_BREAK_OUTSIDE_LOOP, "Loop control outside a loop", "Break and continue require an enclosing while or for loop.", "fn f() -> void { continue; }", "Remove the statement or move it into a loop."),
    (E_EXTERN_UNKNOWN, "Unknown import", "The platform does not export this name.", "extern \"C\" fn now() -> u64;", "Use an import from the selected platform manifest."),
    (E_EXTERN_SIG_MISMATCH, "Import signature mismatch", "Calling convention, parameter modes, types and return type must match the platform.", "extern \"C\" fn zorn_log_i64(x: u64) caps [log] -> void;", "Use the expected platform signature."),
    (E_EXTERN_CAP_MISMATCH, "Import capability mismatch", "An extern cannot change the effects of its provider.", "extern \"C\" fn zorn_clock_now_ns() -> u64;", "Declare exactly the capability listed by the platform."),
    (E_EXTERN_RUN_ONCE, "Import requires a run-once program", "Synchronous standard-stream imports are unavailable inside a live cell.", "extern \"C\" fn zorn_stdin_read(inout b: Bytes, start: usize, count: usize) caps [stdin] -> i64;", "Use the import from a program with top-level statements."),
    (E_CAP_UNKNOWN, "Unknown capability", "This capability is not in the selected platform manifest.", "cell c { caps: [clok]; }", "Use a capability provided by the platform."),
    (E_CAP_MISSING, "Missing caller capability", "Every effect of a called function must be declared by its caller.", "fn now() -> u64 { return zorn_clock_now_ns(); }", "Declare the required capability on the caller or remove the effect."),
    (E_CELL_CAP_EXCEEDED, "Cell capability ceiling exceeded", "A hook or entry cannot declare a capability outside the cell's requested set.", "cell c { caps: []; } fn c.init() caps [clock] -> S { ... }", "Remove the effect or explicitly request it for the cell."),
    (E_IMPURE_MIGRATE, "Impure migration", "A migrate body may call only pure functions; it runs once at the update point and must be deterministic.", "return S { n: cast<i64>(zorn_clock_now_ns()) };", "Compute the new state from old alone."),
    (E_IMPURE_EVAL, "Impure eval unit", "An eval expression can read state and call pure functions, but cannot mutate live state or use capabilities.", "arena_alloc(inout state.pool, 1)", "Remove the effect or run the statements with exec."),
    (E_EVAL_RESULT_NOT_COPY, "Eval result is not Copy", "An eval can only return a Copy value; owned state and arenas cannot be returned.", "state.pool", "Select a Copy field or use state --path to inspect owned state."),
    (E_IMPURE_INVARIANT, "Impure invariant", "An invariant may call only pure functions.", "invariant: zorn_clock_now_ns() > 0;", "Test stored state without an effectful call."),
    (W_CAP_UNUSED, "Unused function capability", "No call in the function body requires this declared capability.", "fn idle() caps [log] -> void {}", "Remove the unused capability."),
    (E_TYPE_MISMATCH, "Type mismatch", "A value does not have the type its context requires, or an operator is not defined for its operand type. There are no implicit conversions; move applies only to owned values.", "fn f(x: u8, y: i8) -> u8 { return x + y; }", "Use a value of the expected type or convert it with the suggested cast<T>(…)."),
    (E_TYPE_ANNOTATION_NEEDED, "Type annotation needed", "None, arena_new(), seq_new() and migrate(…) take their type from the context, and this context gives none.", "let a = arena_new();", "Annotate the binding, for example let a: Arena<i64> = arena_new();."),
    (E_CAST_INVALID, "Invalid conversion", "cast converts between numbers, from bool to an integer, and between a C-like enum and u32; truncate converts between integers only.", "cast<bool>(1)", "Use a listed conversion, or compare with != 0 to get a bool."),
    (E_UNKNOWN_NAME, "Unknown name", "No binding, parameter or function of this name is in scope.", "return missing;", "Declare the name or correct its spelling."),
    (E_UNKNOWN_VARIANT, "Unknown variant", "The enum declares no variant of this name.", "Mode::Missing", "Use one of the variants listed in the details."),
    (E_VARIANT_PAYLOAD, "Variant payload mismatch", "A payload variant is constructed as Name::V(e) and matched as Name::V(x) or Name::V(_); a unit variant takes no parentheses. details.payload is the declared payload type, or null for a unit variant.", "enum R { Ok(i64), Empty } let r = R::Ok; let e = R::Empty(1);", "Add the payload the variant declares, or remove the parentheses from a unit variant."),
    (E_UNKNOWN_FIELD, "Unknown field", "The struct declares no field of this name.", "State { n: 0, foreign: 1 }", "Use one of the fields listed in the details."),
    (E_MISSING_FIELD, "Missing field", "A struct literal initializes every field exactly once.", "State {}", "Initialize the fields listed in the details."),
    (E_ARG_COUNT, "Wrong number of arguments", "A call passes exactly one argument per parameter.", "increment()", "Pass the arguments the signature declares."),
    (E_ARG_MODE_MISMATCH, "Argument mode mismatch", "Every call site repeats the parameter's mode: in and inout arguments carry the marker, by-value and move arguments carry none.", "fn inspect(in x: i64) -> i64 { ... } inspect(x)", "Insert or remove the marker as the fix shows."),
    (E_MATCH_NOT_EXHAUSTIVE, "Non-exhaustive match", "A match covers every variant of its enum, or both Some and None.", "match mode { Mode::Ready => {} }", "Add arms for the cases listed in the details."),
    (E_MATCH_DUPLICATE_ARM, "Duplicate match arm", "Each case is matched once, and nothing follows a wildcard arm.", "Some(a) => {} Some(b) => {}", "Remove the repeated arm or merge its body."),
    (E_DIV_ZERO_CONST, "Constant division by zero", "The divisor of / or % is a constant zero, which would always trap.", "x / 0", "Divide by a nonzero value."),
    (E_INDEX_OOB_CONST, "Constant index out of bounds", "A constant array index is not below the array length.", "let a: [i64; 2] = [0; 2]; a[2]", "Use an index below the length."),
    (E_LITERAL_RANGE, "Literal out of range", "The literal has no value of its type; a negated literal is checked as one constant.", "let x: u8 = 256;", "Use a literal that fits or a wider type."),
    (E_INTERNAL, "Invalid compiler state", "The compiler could not reconstruct, encode or generate code for the program it received.", "A live IR without a complete cell manifest.", "Run zorn check first. If it passes, report the failure with the source or base IR and patch."),
    (E_PATCH_CELL_MISMATCH, "Wrong patch target", "The patch must name the running cell.", "cell c { state: S; } / patch d base #12345678 {}", "Retarget the patch or select the correct process."),
    (E_PATCH_STALE_BASE, "Stale patch base", "Another program is running at this target.", "c@12345678 / patch c base #deadbeef {}", "Read the live source before updating the base anchor."),
    (E_APPLY_BASE_REQUIRED, "Apply needs a base", "An edited program must identify the live source it was based on.", "apply counter edited.zorn", "Pass --base with the ir_hash returned by source --json when you fetched the program."),
    (E_APPLY_MIGRATE_FILE, "Invalid apply migration file", "The migration file must be a patch against the same cell and base containing only migrate blocks.", "apply counter edited.zorn --migrate full-program.zorn", "Use the migration skeleton from the verifier and fill in the missing conversions."),
    (E_APPLY_UNREPRESENTABLE, "Edit cannot be represented as a patch", "Apply cannot change file footer or cell declaration comments, remove a caps member, or edit an earlier caps member.", "Delete the only caps: []; member from an edited cell.", "Keep unsupported parts unchanged. Attach new comments to a definition or cell member; replace the last caps member with caps: []; to clear the requested ceiling without revoking grants."),
    (E_PATCH_REMOVE_UNKNOWN, "Unknown removal", "No definition with this name and kind exists at this point in the merge.", "fn keep() -> void {} / remove fn gone;", "Remove the directive or correct its name and kind."),
    (E_PATCH_INVARIANT_LIST, "Conflicting invariant edits", "A patch may clear invariants once or replace them, not both.", "invariant: true; / remove invariants; invariant: false;", "Keep just the clear or the replacement invariants."),
    (E_PATCH_NOOP, "Patch changes nothing", "The merged program is identical to its base and no migration was supplied.", "c@12345678 / patch c base #12345678 {}", "Change a definition or supply a state repair."),
    (E_PATCH_CAP_ESCALATION, "Patch needs an explicit grant", "The new ceiling requests capabilities outside the process grants.", "caps: []; / caps: [clock];", "Remove unnecessary capabilities or explicitly grant exactly those listed."),
    (E_PATCH_BAD_HOOK_SIG, "Patch breaks a lifecycle hook", "Every lifecycle hook must accept the merged state type.", "state: S; / fn c.step(in s: S, dt: f64) -> void {}", "Use the expected hook signature."),
    (E_PATCH_MISSING_MIGRATE, "Root state needs a migration", "No conversion builds the new root state from the old root.", "struct S { x: i64 } / struct S { x: i64, y: i64 }", "Provide a migrate block that constructs the new root."),
    (E_MIGRATE_DUPLICATE, "Duplicate conversion", "Only one migrate block may define a given source and target pair.", "struct S { x: i64 } / two migrate S#12345678 -> S (old) blocks", "Keep one conversion for this pair."),
    (W_MIGRATE_UNUSED, "Migration source outside state", "The old state contains no value of this source type.", "state: S; / migrate Unused#12345678 -> Unused (old) { return old; }", "Remove the unreachable migration."),
    (E_MIGRATE_UNDERIVABLE, "Underivable migration", "A nested conversion or a field filled by ..old has no matching migration.", "struct S { x: i64 } / migrate S#12345678 -> S (old) { return S { ..old }; } after adding y", "Initialize the listed fields explicitly or add a migrate block for their types."),
    (E_NOT_COPY, "Owned value used as a copy", "An owned value cannot be passed by value, repeated, or copied out of a field, element or borrow; only whole bindings move.", "fn f(a: Arena<i64>) -> void {}", "Use a move or in parameter, or swap owned parts."),
    (E_MOVE_REQUIRED, "Move required", "An owned binding used as a value must be transferred explicitly.", "let b = a;", "Write move before the binding."),
    (E_USE_AFTER_MOVE, "Use after move", "The binding was moved; it holds no value afterwards, and assigning to it does not revive it.", "let b = move a; arena_len(in a)", "Use the binding that received the value."),
    (E_PARTIAL_MOVE, "Partial move", "Only whole local bindings and move parameters can be moved, not fields, elements or borrows; an owned enum payload is bound only by a consuming match on move of a whole binding.", "return move o.data;", "Move the whole binding, or exchange the part with swap; match move p to own a payload, or write Name::V(_)."),
    (E_CONDITIONAL_MOVE, "Conditional move", "A binding moved on one path must be moved on every path that joins it, because no drop flags exist.", "if flag { consume(move a); }", "Move the binding on every branch, or on none."),
    (E_MOVE_IN_LOOP, "Move inside a loop", "A binding declared outside a loop cannot be moved inside it.", "while c { consume(move a); }", "Declare the binding inside the loop or move it after the loop."),
    (E_MUTATE_IN, "Mutation through an immutable binding", "Only let mut bindings and inout parameters are mutable; an inout argument must be a mutable place.", "let x = 1; x = 2;", "Declare the binding with let mut, or take the parameter inout."),
    (E_ALIAS_CONFLICT, "Overlapping borrows", "An inout argument may not overlap any other in or inout argument of the call, including borrows and moves made while the arguments are evaluated.", "pair(inout n, inout n)", "Pass disjoint places, or bind the inner call's result with let first."),
    (E_RESERVED_NAME, "Reserved name", "Built-in function names and handles cannot name a user function.", "fn arena_len() -> void {}", "Rename the function."),
    (E_SHADOW, "Shadowed name", "A name cannot be bound while another binding of it is in scope; disjoint sibling scopes may reuse it.", "fn f(n: i64) -> void { let n = 1; }", "Choose a different name."),
    (E_FRAME_TOO_LARGE, "Frame too large", "Parameters, locals and temporaries of a function exceed 64 KiB; a returned or stored literal is built in place and needs no temporary.", "fn f(a: [u8; 65537]) -> void {}", "Keep large data in state and pass it by in or inout."),
    (W_UNUSED_VARIABLE, "Unused variable", "A local binding is never used. Names starting with _ are exempt.", "let unused = 1;", "Remove the binding or prefix its name with _."),
    (W_UNUSED_PARAM, "Unused parameter", "A parameter is never used. Names starting with _ are exempt.", "fn f(unused: i64) -> void {}", "Remove the parameter or prefix its name with _."),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fetched_ir_reports_both_passes_in_canonical_source_order() {
        let src = "fn  idle( ) caps [clock] -> void {} extern \"C\" fn missing() -> void;";
        let ast = zorn_syntax::parse_program(src, "local.zorn").0.unwrap();
        let (ir, errors) = zorn_ir::lower(ast);
        assert!(errors.is_empty(), "{errors:?}");
        let fetched = zorn_ir::parse(&zorn_ir::emit(&ir).unwrap()).unwrap();
        let (canonical, _) = zorn_ir::render_source(&fetched);
        let diagnostics = check_capabilities(&fetched, Platform::base());
        let locations: Vec<_> = diagnostics.iter().map(|d| {
            (d.code, d.span.file.as_ref(), &canonical[d.span.start..d.span.end])
        }).collect();
        assert_eq!(locations, [("W_CAP_UNUSED", "source.zorn", "clock"), ("E_EXTERN_UNKNOWN", "source.zorn", "missing")]);
    }
}
