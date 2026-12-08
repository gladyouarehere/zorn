use std::{fs, path::Path};

use zorn_check::check_structure;
use zorn_ir::ProgramIr;
use zorn_syntax::{Diagnostic, parse_program};
use serde_json::json;

fn ir(source: &str) -> ProgramIr {
    let (ast, errors) = parse_program(source, "input.zorn");
    assert!(errors.is_empty(), "{errors:?}");
    let (ir, errors) = zorn_ir::lower(ast.unwrap());
    assert!(errors.is_empty(), "{errors:?}");
    ir
}

fn check(source: &str) -> Vec<Diagnostic> { check_structure(&ir(source)) }

const CELL: &str = "struct S { n: i64 } fn c.init() -> S { return S { n: 0 }; }
fn c.step(inout data: S, delta: f64) caps [clock] -> void {} cell c { state: S; caps: [clock]; }";

#[test]
fn structure_conformance() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../tests/conformance/check");
    for case in [
        "fail/no-cell", "fail/two-cells", "fail/missing-init-hook", "fail/init-result-not-state",
        "fail/step-state-not-inout", "fail/step-time-parameter-not-f64", "fail/destroy-state-not-inout",
        "fail/missing-return-branch", "fail/while-is-not-a-return-path", "fail/break-outside-loop",
        "fail/continue-outside-loop", "pass/state-entry-and-destroy-hook", "pass/return-from-all-enum-arms",
        "pass/return-from-both-branches", "pass/exhaustive-option-with-wildcard",
    ] {
        let source = fs::read_to_string(root.join(format!("{case}.zorn"))).unwrap();
        let expected = source.lines().next().unwrap().strip_prefix("//! expect: ").unwrap();
        let diagnostics = check(&source);
        let actual = match diagnostics.as_slice() {
            [] => "ok".to_owned(),
            [d] => format!("{} @ {}:{}", d.code, d.span.line, d.span.col),
            _ => panic!("{case}: {diagnostics:?}"),
        };
        assert_eq!(actual, expected, "{case}");
    }
}

#[test]
fn hooks_match_only_the_cell_and_exact_calling_contract() {
    assert!(check(CELL).is_empty());
    for (before, after) in [("c.step", "other.step"), ("delta: f64", "in delta: f64"),
        ("inout data: S", "inout data: S, extra: i64"), ("-> void {}", "-> i64 { return 1; }")] {
        let diagnostics = check(&CELL.replace(before, after));
        let [d] = &diagnostics[..] else { panic!("{after}: {diagnostics:?}") };
        assert_eq!(d.code, "E_HOOK_SIG");
        assert_eq!(d.details["expected"], "fn c.step(inout S, f64) -> void");
        assert_eq!(d.details["found"].is_null(), after == "other.step");
    }
    for (decl, count) in [("", 0), ("state: S; state: S;", 2)] {
        let diagnostics = check(&CELL.replace("state: S;", decl));
        let [d] = &diagnostics[..] else { panic!("{decl}: {diagnostics:?}") };
        assert_eq!(d.code, "E_HOOK_SIG");
        assert_eq!(d.details["found_state_count"], count);
    }
    let empty = check("");
    assert_eq!(empty[0].details, json!({"expected":1,"found":0}));
}

#[test]
fn fetched_ir_reports_missing_hooks_at_canonical_cell_name() {
    let original = ir("struct S {n:i64} cell   living{ state:S; }");
    let fetched = zorn_ir::parse(&zorn_ir::emit(&original).unwrap()).unwrap();
    let (canonical, _) = zorn_ir::render_source(&fetched);
    let diagnostics = check_structure(&fetched);
    let functions: Vec<_> = diagnostics.iter().map(|d| {
        assert_eq!(d.code, "E_HOOK_SIG");
        assert_eq!(d.span.file.as_ref(), "source.zorn");
        assert_eq!(&canonical[d.span.start..d.span.end], "living");
        d.details["function"].as_str().unwrap()
    }).collect();
    assert_eq!(functions, ["living.init", "living.step"]);
}

#[test]
fn nested_branches_loops_and_unreachable_control() {
    let src = format!("{CELL}
fn f(b: bool, v: Option<i64>, in a: Arena<i64>) -> i64 {{
    if b {{ return 1; }} else if b {{ return 2; }} else {{
        match v {{ Some(x) => {{ return x; }}, None => {{ return 3; }}, }}
    }}
}}
fn g(in a: Arena<i64>) -> void {{
    for h in handles(in a) {{ while true {{ if true {{ break; }} else {{ continue; }} }} }}
    for i in 0..1 {{ continue; }}
}}");
    assert!(check(&src).is_empty());
    let broken = src.replace("return 3;", "").replace("for i in 0..1 { continue; }", "return; break; continue;");
    let diagnostics = check(&broken);
    let findings: Vec<_> = diagnostics.iter().map(|d| (d.code, broken[d.span.start..d.span.end].trim())).collect();
    assert_eq!(findings, [("E_MISSING_RETURN", "f"), ("E_BREAK_OUTSIDE_LOOP", "break;"), ("E_BREAK_OUTSIDE_LOOP", "continue;")]);
    for iter in ["i in 0..1", "h in handles(in a)"] {
        let src = format!("{CELL} fn f(in a: Arena<i64>) -> i64 {{ for {iter} {{ return 0; }} }}");
        let diagnostics = check(&src);
        assert!(matches!(&diagnostics[..], [d] if d.code == "E_MISSING_RETURN"));
    }
}
