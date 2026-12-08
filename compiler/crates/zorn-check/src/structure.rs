use zorn_ir::{ProgramIr, qname, signature};
use zorn_syntax::{Block, CellMemberKind, Diagnostic, Else, FileKind, Item, ItemKind, Mode, Primitive, Span, Stmt, StmtKind, Type, TypeKind};
use serde_json::json;

use crate::error;

/// Check lifecycle signatures and structural control flow, not expression types or match coverage.
pub fn check_structure(ir: &ProgramIr) -> Vec<Diagnostic> {
    let FileKind::Program(items) = &ir.ast.kind else {
        return vec![error("E_FILE_KIND", &ir.ast.span, "Expected a complete program, not a patch", json!({"expected":"program"}))];
    };
    let mut out = Vec::new();
    // A program with top-level statements is a run-once program without a cell (DESIGN.md §10.6.1).
    let mains: Vec<_> = items.iter().filter_map(|item| match &item.kind {
        ItemKind::Main(block) => Some(block),
        _ => None,
    }).collect();
    if let [first, rest @ ..] = mains.as_slice() {
        for block in rest {
            let span = block.kind.first().map_or(&block.span, |stmt| &stmt.span);
            out.push(error("E_MAIN_SPLIT", span, "Top-level statements must form one contiguous main block",
                json!({"main_line": first.span.line})));
        }
        let cells: Vec<_> = items.iter().filter(|item| matches!(item.kind, ItemKind::Cell { .. })).collect();
        for cell in &cells {
            out.push(error("E_CELL_COUNT", cell.diagnostic_span(), "A program with top-level statements declares no cell",
                json!({"expected":0, "found":cells.len()})));
        }
        check_flow(zorn_ir::MAIN_BLOCK, first, false, &first.span, &mut out);
    }
    let mut cells = items.iter().filter_map(|item| match &item.kind {
        ItemKind::Cell { name, members } if mains.is_empty() => Some((item, name, members)),
        _ => None,
    });
    match (cells.next(), cells.next()) {
        _ if !mains.is_empty() => {}
        (Some((cell, name, members)), None) => {
            let mut states = members.iter().filter_map(|m| match &m.kind {
                CellMemberKind::State(state) => Some((state, &m.span)),
                _ => None,
            });
            match (states.next(), states.next()) {
                (Some((state, _)), None) => check_hooks(items, name, state, cell.diagnostic_span(), &mut out),
                (_, second) => {
                    let (span, count) = second.map_or((cell.diagnostic_span(), 0), |(_, span)| (span, 2 + states.count()));
                    out.push(error("E_HOOK_SIG", span, format!("Cell {name} needs exactly one state for its lifecycle hooks"),
                        json!({"cell":name, "expected_state_count":1, "found_state_count":count})));
                }
            }
        }
        (_, second) => {
            // A composed program carries the last member's EOF as its precise diagnostic anchor.
            let root = &ir.ast.span;
            let (span, count) = second.map_or_else(|| (items.first().filter(|_| root.start != root.end).map_or(root, |i| &i.span), 0),
                |(item, _, _)| (&item.span, 2 + cells.count()));
            out.push(error("E_CELL_COUNT", span, format!("Expected one cell, found {count}"), json!({"expected":1,"found":count})));
        }
    }
    for item in items {
        if let ItemKind::Function(f) = &item.kind {
            check_flow(&qname(&f.signature.name), &f.body, f.signature.ret.is_some(), item.diagnostic_span(), &mut out);
        }
    }
    out.sort_by_key(|d| d.span.start);
    out
}

fn check_hooks(items: &[Item], cell: &str, state: &str, cell_span: &Span, out: &mut Vec<Diagnostic>) {
    let is_state = |ty: &Type| matches!(&ty.kind, TypeKind::Named(n) if n.name == state && n.hash.is_none());
    for hook in ["init", "step", "destroy"] {
        let found = items.iter().find_map(|item| match &item.kind {
            ItemKind::Function(f) if f.signature.name.name == cell && f.signature.name.member.as_deref() == Some(hook) =>
                Some((&f.signature, item.diagnostic_span())),
            _ => None,
        });
        if let Some((sig, _)) = found {
            let valid = match (hook, sig.params.as_slice()) {
                ("init", []) => sig.ret.as_ref().is_some_and(is_state),
                ("step", [s, dt]) => sig.ret.is_none() && s.mode == Mode::InOut && is_state(&s.ty)
                    && dt.mode == Mode::Value && dt.ty.kind == TypeKind::Primitive(Primitive::F64),
                ("destroy", [s]) => sig.ret.is_none() && s.mode == Mode::InOut && is_state(&s.ty),
                _ => false,
            };
            if valid { continue; }
        } else if hook == "destroy" { continue; }

        let name = format!("{cell}.{hook}");
        let expected = match hook {
            "init" => format!("fn {name}() -> {state}"),
            "step" => format!("fn {name}(inout {state}, f64) -> void"),
            _ => format!("fn {name}(inout {state}) -> void"),
        };
        let span = found.map_or(cell_span, |(_, span)| span);
        out.push(error("E_HOOK_SIG", span, format!("Expected lifecycle hook: {expected}"),
            json!({"function":name, "expected":expected, "found":found.map(|(sig, _)| signature(sig))})));
    }
}

/// Structural control flow of one body: misplaced `break`/`continue`, and `E_MISSING_RETURN`
/// at `span` when a body that must return a value can fall through.
pub(crate) fn check_flow(name: &str, body: &Block, returns_value: bool, span: &Span, out: &mut Vec<Diagnostic>) {
    if !block_returns(body, false, out) && returns_value {
        out.push(error("E_MISSING_RETURN", span, format!("{name} can finish without returning a value"), json!({"function":name})));
    }
}

fn block_returns(block: &Block, in_loop: bool, out: &mut Vec<Diagnostic>) -> bool {
    let mut returns = false;
    for stmt in &block.kind {
        // Visit even unreachable statements: misplaced break/continue is a lexical error.
        returns |= stmt_returns(stmt, in_loop, out);
    }
    returns
}

fn stmt_returns(stmt: &Stmt, in_loop: bool, out: &mut Vec<Diagnostic>) -> bool {
    match &stmt.kind {
        StmtKind::Return(_) => true,
        StmtKind::If { then, otherwise, .. } => {
            let left = block_returns(then, in_loop, out);
            let right = match otherwise {
                Some(Else::Block(b)) => block_returns(b, in_loop, out),
                Some(Else::If(s)) => stmt_returns(s, in_loop, out),
                None => false,
            };
            left && right
        }
        StmtKind::Match { arms, .. } => {
            // The type checker separately requires exhaustiveness for the scrutinee type.
            let mut returns = !arms.kind.is_empty();
            for arm in &arms.kind { returns &= block_returns(&arm.kind.1, in_loop, out); }
            returns
        }
        StmtKind::While { body, .. } | StmtKind::For { body, .. } => {
            block_returns(body, true, out);
            false
        }
        StmtKind::Break | StmtKind::Continue if !in_loop => {
            let keyword = if matches!(stmt.kind, StmtKind::Break) { "break" } else { "continue" };
            out.push(error("E_BREAK_OUTSIDE_LOOP", &stmt.span, format!("{keyword} requires an enclosing loop"), json!({"statement":keyword})));
            false
        }
        _ => false,
    }
}
