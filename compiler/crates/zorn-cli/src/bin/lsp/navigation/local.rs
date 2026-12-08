//! Lexical navigation of local bindings. Types still come exclusively from the verifier.
use zorn_syntax::{Block, Else, Expr, ExprKind, ForIter, Function, Item, Pattern, Span, Stmt, StmtKind};
use super::{Link, Typed};

#[derive(Clone)]
struct Binding { name: String, span: Span }

type Scope = Vec<Binding>;

pub(super) fn function(item: &Item, function: &Function, links: &mut Vec<Link>, typed: &mut Vec<Typed>) {
    let mut scope = Vec::new();
    for (index, param) in function.signature.params.iter().enumerate() {
        if let Some(span) = item.part(index) {
            bind(&mut scope, &param.name, span, links);
            typed.push(Typed { span: span.clone(), ty: zorn_ir::type_name(&param.ty) });
        }
    }
    block_inner(&function.body, &scope, links, typed);
}

pub(super) fn block(block: &Block, links: &mut Vec<Link>, typed: &mut Vec<Typed>) {
    block_inner(block, &Vec::new(), links, typed);
}

fn bind(scope: &mut Scope, name: &str, span: &Span, links: &mut Vec<Link>) {
    scope.push(Binding { name: name.into(), span: span.clone() });
    links.push(Link { span: span.clone(), target: span.clone() });
}

fn expression(expr: &Expr, scope: &Scope, links: &mut Vec<Link>) {
    zorn_ir::visit_exprs(expr, |expr| {
        if let ExprKind::Name(name) = &expr.kind
            && let Some(binding) = scope.iter().rev().find(|binding| &binding.name == name) {
            links.push(Link { span: expr.span.clone(), target: binding.span.clone() });
        }
    });
}

fn block_inner(block: &Block, outer: &Scope, links: &mut Vec<Link>, typed: &mut Vec<Typed>) {
    let mut scope = outer.clone();
    for stmt in &block.kind { statement(stmt, &mut scope, links, typed); }
}

fn statement(stmt: &Stmt, scope: &mut Scope, links: &mut Vec<Link>, typed: &mut Vec<Typed>) {
    match &stmt.kind {
        StmtKind::Let { name, ty, value, .. } => {
            expression(value, scope, links);
            if let Some(span) = stmt.focus.as_deref() {
                bind(scope, name, span, links);
                let ty = ty.as_deref().map(zorn_ir::type_name)
                    .or_else(|| typed.iter().find(|expr| expr.span == value.span).map(|expr| expr.ty.clone()));
                if let Some(ty) = ty { typed.push(Typed { span: span.clone(), ty }); }
            }
        }
        StmtKind::Assign { place, value, .. } => { expression(place, scope, links); expression(value, scope, links); }
        StmtKind::If { cond, then, otherwise } => {
            expression(cond, scope, links);
            block_inner(then, scope, links, typed);
            match otherwise {
                Some(Else::If(next)) => statement(next, &mut scope.clone(), links, typed),
                Some(Else::Block(block)) => block_inner(block, scope, links, typed),
                None => {}
            }
        }
        StmtKind::While { cond, body } => { expression(cond, scope, links); block_inner(body, scope, links, typed); }
        StmtKind::For { name, iter, body } => {
            match iter {
                ForIter::Range(lo, hi) => { expression(lo, scope, links); expression(hi, scope, links); }
                ForIter::Handles(value) => expression(value, scope, links),
            }
            let mut inside = scope.clone();
            if let Some(span) = stmt.focus.as_deref() { bind(&mut inside, name, span, links); }
            block_inner(body, &inside, links, typed);
        }
        StmtKind::Match { value, arms } => {
            expression(value, scope, links);
            for arm in &arms.kind {
                let mut inside = scope.clone();
                let name = match &arm.kind.0 {
                    Pattern::Some(name) | Pattern::VariantPayload(_, _, Some(name)) => Some(name),
                    _ => None,
                };
                if let (Some(name), Some(span)) = (name, arm.focus.as_deref()) { bind(&mut inside, name, span, links); }
                block_inner(&arm.kind.1, &inside, links, typed);
            }
        }
        StmtKind::Return(Some(expr)) | StmtKind::Assert(expr) | StmtKind::Call(expr) => expression(expr, scope, links),
        StmtKind::Return(None) | StmtKind::Break | StmtKind::Continue => {}
    }
}
