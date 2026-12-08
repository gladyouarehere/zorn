//! `[e; _]` (DESIGN.md §10.3): the contextual repeat keeps its authored `_` through parsing and
//! formatting, has exactly one child, and is not admitted as an array type extent.

use zorn_syntax::{ExprKind, FileKind, ItemKind, StmtKind, fmt_expr, fmt_program, parse_expr, parse_program, parse_type};

const PROGRAM: &str = "\
struct Grid {
    rows: [[u8; 3]; 2],
    flags: [bool; 4],
}

fn fill(v: u8) -> [u8; 5] {
    return [v; _];
}

fn init() -> Grid {
    let mut z: [i64; 3] = [0; _];
    z = [5; 3];
    z = [-5; _];
    return Grid { rows: [[1; _]; _], flags: [false; _] };
}
";

fn expr(source: &str) -> zorn_syntax::Expr {
    let (expr, diagnostics) = parse_expr(source, "e.zorn");
    assert!(diagnostics.is_empty(), "{source}: {diagnostics:?}");
    expr.unwrap()
}

#[test]
fn contextual_repeat_round_trips_and_keeps_its_underscore() {
    let (program, diagnostics) = parse_program(PROGRAM, "grid.zorn");
    assert!(diagnostics.is_empty(), "{diagnostics:#?}");
    let program = program.unwrap();
    assert_eq!(fmt_program(&program), PROGRAM);
    let (reparsed, _) = parse_program(fmt_program(&program), "grid.zorn");
    assert_eq!(reparsed.unwrap(), program);

    // `[v; _]` is its own node with one child and no count; `[5; 3]` keeps the explicit node.
    let FileKind::Program(items) = &program.kind else { panic!("expected a program") };
    let ItemKind::Function(fill) = &items[1].kind else { panic!("expected fill") };
    let StmtKind::Return(Some(value)) = &fill.body.kind[0].kind else { panic!("expected return") };
    let ExprKind::ContextRepeat(child) = &value.kind else { panic!("expected a contextual repeat: {value:?}") };
    assert_eq!(child.kind, ExprKind::Name("v".into()));
    let ItemKind::Function(init) = &items[2].kind else { panic!("expected init") };
    let StmtKind::Assign { value, .. } = &init.body.kind[1].kind else { panic!("expected assignment") };
    assert!(matches!(value.kind, ExprKind::Repeat(..)), "{value:?}");
}

#[test]
fn nested_contextual_repeats_format_canonically() {
    for (input, canonical) in [
        ("[ [ 1 ;_ ] ; _ ]", "[[1; _]; _]"),
        ("[[0u8;_];2]", "[[0u8; _]; 2]"),
        ("[[x;2];_]", "[[x; 2]; _]"),
        ("[f( a ) ;_]", "[f(a); _]"),
    ] {
        let expr = expr(input);
        assert_eq!(fmt_expr(&expr), canonical);
        assert_eq!(self::expr(canonical), expr);
    }
    let ExprKind::ContextRepeat(inner) = expr("[[1; _]; _]").kind else { panic!() };
    assert!(matches!(inner.kind, ExprKind::ContextRepeat(_)));
}

#[test]
fn underscore_is_not_an_array_type_extent() {
    for ty in ["[u8; _]", "[[u8; 2]; _]"] {
        let (parsed, diagnostics) = parse_type(ty, "t.zorn");
        assert!(parsed.is_none());
        assert_eq!(diagnostics[0].code, "E_PARSE_UNEXPECTED_TOKEN", "{ty}: {diagnostics:?}");
    }
    let (_, diagnostics) = parse_program("struct S { x: [i64; _] }", "s.zorn");
    assert_eq!(diagnostics.iter().map(|d| d.code).collect::<Vec<_>>(), ["E_PARSE_UNEXPECTED_TOKEN"]);
    // Neither a cast target nor a binding annotation admits `_`.
    for source in ["fn f() -> void { let a: [u8; _] = [0; _]; }", "fn f() -> void { let a = cast<[u8; _]>(0); }"] {
        let (_, diagnostics) = parse_program(source, "s.zorn");
        assert_eq!(diagnostics.first().map(|d| d.code), Some("E_PARSE_UNEXPECTED_TOKEN"), "{source}");
    }
}
