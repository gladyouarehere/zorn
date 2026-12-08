use zorn_syntax::{Block, CellMemberKind, Else, ExprKind, FileKind, ForIter, ItemKind, NamedType,
    PatchItemKind, Pattern, Program, Signature, Span, Stmt, StmtKind};

pub(crate) enum Event<'a> {
    Function(&'a Signature), EndFunction,
    /// The main block of a run-once program; ends with `EndFunction`.
    Main,
    Expr(&'a zorn_syntax::Expr), Type(&'a zorn_syntax::Type), Old(&'a NamedType, &'a Span),
    Local(Option<&'a zorn_syntax::Type>), Range, Handle, Payload(usize),
    /// A `Name::V(x)` binder, whose type is the payload of variant `V` of the scrutinee's enum.
    VariantBinder(&'a str),
}
use Event::*;

type Visit<'a, 'b> = &'b mut dyn FnMut(Event<'a>);

pub(crate) fn expressions(ast: &Program, mut f: impl FnMut(&zorn_syntax::Expr)) {
    program(ast, &mut |event| if let Expr(e) = event { f(e) });
}

/// Visit expression nodes in the same preorder as the IR's expression type slots.
pub fn visit_block_exprs(b: &Block, mut visit: impl FnMut(&zorn_syntax::Expr)) {
    block(b, &mut |event| if let Expr(e) = event { visit(e) });
}

pub fn visit_exprs(e: &zorn_syntax::Expr, mut visit: impl FnMut(&zorn_syntax::Expr)) {
    expr(e, &mut |event| if let Expr(e) = event { visit(e) });
}

/// The number of expression type slots of one top-level item of a program.
pub fn item_expression_count(item: &zorn_syntax::Item) -> usize {
    let mut count = 0;
    program_item(item, &mut |event| if let Expr(_) = event { count += 1 });
    count
}

fn program_item<'a>(item: &'a zorn_syntax::Item, f: Visit<'a, '_>) {
    match &item.kind {
        ItemKind::Function(fun) => function(fun, f),
        ItemKind::Cell { members, .. } => for member in members { cell(&member.kind, f); },
        ItemKind::Main(b) => {
            f(Main);
            block(b, f);
            f(EndFunction);
        }
        _ => {}
    }
}

pub(crate) fn program<'a>(ast: &'a Program, f: Visit<'a, '_>) {
    match &ast.kind {
        FileKind::Program(items) => for item in items { program_item(item, f); },
        FileKind::Patch(patch) => for item in &patch.kind.items {
            match &item.kind {
                PatchItemKind::Function(fun) => function(fun, f),
                PatchItemKind::Member(member) => cell(member, f),
                PatchItemKind::Migrate { body, .. } => block(body, f),
                _ => {}
            }
        },
    }
}

fn function<'a>(fun: &'a zorn_syntax::Function, f: Visit<'a, '_>) {
    f(Function(&fun.signature));
    block(&fun.body, f);
    f(EndFunction);
}

fn cell<'a>(member: &'a CellMemberKind, f: Visit<'a, '_>) {
    if let CellMemberKind::Invariant(e) = member { expr(e, f); }
}

pub(crate) fn block<'a>(b: &'a Block, f: Visit<'a, '_>) {
    for s in &b.kind { stmt(s, f); }
}

fn stmt<'a>(s: &'a Stmt, f: Visit<'a, '_>) {
    use StmtKind as S;
    match &s.kind {
        S::Let { ty, value, .. } => {
            if let Some(t) = ty { f(Type(t)); }
            f(Local(ty.as_deref())); expr(value, f);
        }
        S::Assign { place, value, .. } => { expr(place, f); expr(value, f); }
        S::If { cond, then, otherwise } => {
            expr(cond, f); block(then, f);
            match otherwise { Some(Else::If(s)) => stmt(s, f), Some(Else::Block(b)) => block(b, f), None => {} }
        }
        S::While { cond, body } => { expr(cond, f); block(body, f); }
        S::For { iter, body, .. } => {
            match iter { ForIter::Range(lo, hi) => { f(Range); expr(lo, f); expr(hi, f); }, ForIter::Handles(e) => { f(Handle); expr(e, f); } }
            block(body, f);
        }
        S::Match { value, arms } => {
            // Some binders take the payload type of this scrutinee, not an arm expression.
            let payloads = arms.kind.iter().filter(|a| matches!(a.kind.0, Pattern::Some(_))).count();
            if payloads != 0 { f(Payload(payloads)); }
            for arm in &arms.kind {
                if let Pattern::VariantPayload(_, v, Some(_)) = &arm.kind.0 { f(VariantBinder(v)); }
            }
            expr(value, f);
            for arm in &arms.kind {
                if let Pattern::Variant(t, _) | Pattern::VariantPayload(t, ..) = &arm.kind.0 { f(Old(t, arm.part(0).unwrap_or(&arm.span))); }
                block(&arm.kind.1, f);
            }
        }
        S::Return(Some(e)) | S::Assert(e) | S::Call(e) => expr(e, f),
        S::Break | S::Continue | S::Return(None) => {}
    }
}

fn expr<'a>(e: &'a zorn_syntax::Expr, f: Visit<'a, '_>) {
    use ExprKind as E;
    f(Expr(e));
    match &e.kind {
        E::Call(_, args) => for a in args { expr(&a.value, f); },
        E::Struct { fields, .. } => for (_, v) in fields { expr(v, f); },
        E::Array(items) => for v in items { expr(v, f); },
        E::Cast { ty, value, .. } => { f(Type(ty)); expr(value, f); }
        E::Repeat(v, _) | E::ContextRepeat(v) | E::Some(v) | E::Migrate(v) | E::Field(v, _) | E::Move(v) | E::Unary(_, v) => expr(v, f),
        E::Binary(_, l, r) | E::Index(l, r) => { expr(l, f); expr(r, f); }
        E::Variant(t, _) => f(Old(t, e.part(0).unwrap_or(&e.span))),
        E::VariantPayload(t, _, v) => { f(Old(t, e.part(0).unwrap_or(&e.span))); expr(v, f); }
        E::Integer(_) | E::Float(_) | E::String(_) | E::Bool(_) | E::Name(_) | E::None => {}
    }
}
