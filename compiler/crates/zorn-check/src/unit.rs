//! Checked wrappers around source submitted to a running cell (DESIGN.md §8.6).
use zorn_ir::{DropPlan, ProgramIr, TypeTable, visit_block_exprs};
use zorn_syntax::{Block, CellMemberKind, Diagnostic, ItemKind, Node, Span, StmtKind, diag::Severity,
    parse_expr, parse_stmts, parse_type};
use serde_json::json;

use crate::{Access, Binding, Effects, Purity, Return, Scope, UnitCheck, body, check_body_return,
    check_expr, error, program_items};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnitKind { Eval, Exec }

/// The verified wrapper and the information needed to lower it against its exact live IR.
#[derive(Debug)]
pub struct CheckedUnit {
    kind: UnitKind,
    base_ir_hash: String,
    source: String,
    body: Block,
    result_type: Option<String>,
    expression_types: Vec<Option<String>>,
    drops: DropPlan,
    new_types: TypeTable,
    diagnostics: Vec<Diagnostic>,
}

impl CheckedUnit {
    pub fn kind(&self) -> UnitKind { self.kind }
    pub fn base_ir_hash(&self) -> &str { &self.base_ir_hash }
    pub fn source(&self) -> &str { &self.source }
    /// Eval's expression is a synthetic `return`; its source locations are unchanged.
    pub fn body(&self) -> &Block { &self.body }
    /// Canonical type spelling, or `None` for a void exec.
    pub fn result_type(&self) -> Option<&str> { self.result_type.as_deref() }
    /// One filled slot per expression, in `zorn_ir::visit_block_exprs` preorder.
    pub fn expression_types(&self) -> &[Option<String>] { &self.expression_types }
    pub fn drops(&self) -> &DropPlan { &self.drops }
    /// Layouts inferred by this unit that are not already in the live program.
    pub fn new_types(&self) -> &TypeTable { &self.new_types }
    /// Nonfatal diagnostics from the verifier.
    pub fn diagnostics(&self) -> &[Diagnostic] { &self.diagnostics }
}

/// Check a single expression against an already verified live program.
pub fn check_eval(live: &ProgramIr, expr_src: &str) -> Result<CheckedUnit, Vec<Diagnostic>> {
    check_source(expr_src, "<eval>")?;
    let (expr, diagnostics) = parse_expr(expr_src, "<eval>");
    let expr = expr.ok_or(diagnostics)?;
    let span = expr.span.clone();
    let ret = node(StmtKind::Return(Some(Box::new(expr))), span.clone());
    let mut block = node(vec![ret], span);
    prepare_block(live, &mut block, None)?;
    let StmtKind::Return(Some(expr)) = &block.kind[0].kind else { unreachable!() };
    let mut checked = check_expr(live, expr, None, &scope(live, UnitKind::Eval, &expr.span)?);
    for diagnostic in &mut checked.diagnostics {
        if diagnostic.code == "E_MUTATE_IN" { impure_mutation(diagnostic); }
    }
    if let Some(ty) = &checked.ty
        && !live.types.get(ty).or_else(|| checked.new_types.get(ty)).is_some_and(|layout| layout.copy)
    {
        let hint = "Select a Copy field or use state --path to inspect owned state";
        checked.diagnostics.push(error("E_EVAL_RESULT_NOT_COPY", &expr.span,
            format!("An eval result must be Copy, found {ty}. {hint}"), json!({"type": ty, "hint": hint})));
    }
    finish(live, UnitKind::Eval, expr_src, block, checked)
}

/// Check unbraced statements with exclusive access to `state` and the cell's capability ceiling.
/// `None` means void. A supplied result is exactly one storable Copy type.
pub fn check_exec(live: &ProgramIr, stmts_src: &str, result_type: Option<&str>) -> Result<CheckedUnit, Vec<Diagnostic>> {
    check_statements(live, UnitKind::Exec, stmts_src, result_type)
}

/// Check the CLI's read-only call wrapper. It may mutate private locals for `inout` arguments,
/// but cannot mutate the live state or use capabilities.
pub fn check_call_eval(live: &ProgramIr, stmts_src: &str, result_type: &str) -> Result<CheckedUnit, Vec<Diagnostic>> {
    check_statements(live, UnitKind::Eval, stmts_src, Some(result_type))
}

fn check_statements(live: &ProgramIr, kind: UnitKind, source: &str, result: Option<&str>) -> Result<CheckedUnit, Vec<Diagnostic>> {
    let (name, file) = match kind { UnitKind::Eval => ("eval", "<eval>"), UnitKind::Exec => ("exec", "<exec>") };
    check_source(source, file)?;
    let (block, diagnostics) = parse_stmts(source, file);
    let mut block = block.ok_or(diagnostics)?;
    let annotation = if let Some(result) = result {
        let (ty, diagnostics) = parse_type(result, file);
        Some(ty.ok_or(diagnostics)?)
    } else { None };
    prepare_block(live, &mut block, annotation.as_ref())?;
    let ret = annotation.as_ref().map_or(Return::Spelling(None), Return::Copy);
    let scope = scope(live, kind, &block.span)?;
    let mut checked = check_body_return(live, name, &[], ret, &block, &scope, None);
    if kind == UnitKind::Eval {
        for diagnostic in &mut checked.diagnostics {
            if diagnostic.code == "E_MUTATE_IN" && diagnostic.details["binding"] == "state" {
                impure_mutation(diagnostic);
            }
        }
    }
    finish(live, kind, source, block, checked)
}

fn prepare_block(live: &ProgramIr, block: &mut Block, result: Option<&zorn_syntax::Type>) -> Result<(), Vec<Diagnostic>> {
    live.resolve_block_calls(block);
    let diagnostics = crate::modules::check_unit_visibility(program_items(live), block, result);
    if diagnostics.is_empty() { Ok(()) } else { Err(diagnostics) }
}

fn scope(live: &ProgramIr, kind: UnitKind, span: &Span) -> Result<Scope<'static>, Vec<Diagnostic>> {
    let mut state = None;
    let mut caps = &[][..];
    if let Some(members) = program_items(live).iter().find_map(|item| match &item.kind {
        ItemKind::Cell { members, .. } => Some(members),
        _ => None,
    }) {
        for member in members {
            match &member.kind {
                CellMemberKind::State(ty) => state = Some(ty),
                CellMemberKind::Caps(list) => caps = list,
                CellMemberKind::Invariant(_) => {}
            }
        }
    }
    let Some(state) = state else { return Err(invalid_live(span, "missing cell state")); };
    let (access, effects) = match kind {
        UnitKind::Eval => (Access::ReadOnly, Effects::Pure(Purity::Eval)),
        UnitKind::Exec => (Access::InOut, Effects::Within(caps.to_vec())),
    };
    Ok(Scope { bindings: vec![Binding { name: "state".into(), ty: state.clone(), access }], effects, migrate: None })
}

fn impure_mutation(diagnostic: &mut Diagnostic) {
    diagnostic.code = "E_IMPURE_EVAL";
    diagnostic.message.push_str("; use exec to mutate live state");
}

fn finish(live: &ProgramIr, kind: UnitKind, source: &str, block: Block, checked: UnitCheck) -> Result<CheckedUnit, Vec<Diagnostic>> {
    let UnitCheck { mut diagnostics, expression_types, ty, drops, new_types } = checked;
    if diagnostics.iter().any(|d| d.severity == Severity::Error) {
        diagnostics.sort_by_key(|d| d.span.start);
        return Err(diagnostics);
    }
    if let Some(untyped) = expression_types.iter().position(Option::is_none) {
        let mut slot = 0;
        visit_block_exprs(&block, |e| {
            if slot == untyped {
                diagnostics.push(error("E_TYPE_ANNOTATION_NEEDED", &e.span, "Cannot determine the type of this expression", json!(null)));
            }
            slot += 1;
        });
        diagnostics.sort_by_key(|d| d.span.start);
        return Err(diagnostics);
    }
    let base_ir_hash = zorn_ir::finalize(live, None).map_err(|why| invalid_live(&block.span, &why))?.ir_hash;
    Ok(CheckedUnit { kind, base_ir_hash, source: source.into(), body: block, result_type: ty,
        expression_types, drops, new_types, diagnostics })
}

fn invalid_live(span: &Span, reason: &str) -> Vec<Diagnostic> {
    vec![error("E_INTERNAL", &body::at(span, false), format!("Invalid live IR: {reason}"), json!({"reason": reason}))]
}

fn check_source(source: &str, file: &str) -> Result<(), Vec<Diagnostic>> {
    let Some(start) = source.find('\0') else { return Ok(()); };
    let before = &source[..start];
    let line = before.bytes().filter(|&b| b == b'\n').count() + 1;
    let col = before.rsplit('\n').next().unwrap_or("").chars().count() + 1;
    let span = Span { file: file.into(), start, end: start + 1, line, col, end_line: line, end_col: col + 1 };
    // The unit descriptor stores submitted source as a C string.
    Err(vec![error("E_LEX_UNEXPECTED_CHAR", &span, "Unit source cannot contain a literal NUL; use \\0 inside strings", json!({"character": "\0"}))])
}

fn node<T>(kind: T, span: Span) -> Node<T> {
    Node { kind, span, focus: None, cap_locations: None, parts: None, trivia: Default::default() }
}
