use std::{fs, path::Path};

use zorn_check::{Platform, check_capabilities};
use zorn_ir::{ProgramIr, lower};
use zorn_syntax::{Diagnostic, FileKind, ItemKind, diag::Severity, parse_program};
use serde_json::json;

fn ir(source: &str) -> ProgramIr {
    let (ast, errors) = parse_program(source, "input.zorn");
    assert!(errors.is_empty(), "{errors:?}");
    let (ir, errors) = lower(ast.unwrap());
    assert!(errors.is_empty(), "{errors:?}");
    ir
}

fn check(source: &str) -> Vec<Diagnostic> {
    check_capabilities(&ir(source), Platform::base())
}

fn apply_fix(source: &str, diagnostic: &Diagnostic) -> String {
    let [fix] = diagnostic.fixes.as_slice() else { panic!("expected one fix: {diagnostic:?}") };
    assert_eq!(fix.span.start, fix.span.end);
    let mut fixed = source.to_owned();
    fixed.insert_str(fix.span.start, &fix.replacement);
    fixed
}

#[test]
fn capability_conformance() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../tests/conformance/check");
    for case in [
        "fail/call-needs-capability.zorn",
        "fail/caller-needs-transitive-capability.zorn",
        "fail/entry-exceeds-capability-ceiling.zorn",
        "fail/hook-exceeds-capability-ceiling.zorn",
        "fail/impure-invariant.zorn",
        "fail/unknown-capability.zorn",
        "pass/warn-unused-capability.zorn",
        "pass/pure-extern-in-invariant.zorn",
    ] {
        let source = fs::read_to_string(root.join(case)).unwrap();
        let expected = source.lines().next().unwrap().strip_prefix("//! expect: ").unwrap();
        let diagnostics = check(&source);
        if expected == "ok" {
            assert!(diagnostics.is_empty(), "{case}: {diagnostics:?}");
            continue;
        }
        let [diagnostic] = diagnostics.as_slice() else { panic!("{case}: {diagnostics:?}") };
        assert_eq!(format!("{} @ {}:{}", diagnostic.code, diagnostic.span.line, diagnostic.span.col), expected, "{case}");
        assert_eq!(diagnostic.severity, if diagnostic.code.starts_with("W_") { Severity::Warning } else { Severity::Error }, "{case}");
        if diagnostic.code == "E_CAP_MISSING" {
            let fixed = check(&apply_fix(&source, diagnostic));
            assert!(fixed.is_empty(), "{case}: {fixed:?}");
        }
    }
}

#[test]
fn forward_and_nested_calls_respect_declared_effects() {
    let source = r#"
extern "C" fn zorn_sqrt_f64(x: f64) -> f64;
extern "C" fn zorn_clock_now_ns() caps [clock] -> u64;
struct State { n: i64 }
cell c {
    state: State;
    caps: [];
    invariant: zorn_sqrt_f64(4.0) > 0.0;
    invariant: pure(effect()) > 0u64;
}
fn c.init() -> State { return State { n: 0 }; }
fn c.step(inout s: State, dt: f64) -> void { s.n = cast<i64>(dt); }
fn caller() -> u64 { return pure(effect()); }
fn pure(x: u64) -> u64 { return x; }
fn effect() caps [clock] -> u64 { return c.helper(in 0u64); }
fn c.helper(in n: u64) caps [clock] -> u64 { return zorn_clock_now_ns() + n; }
"#;
    let diagnostics = check(source);
    let [invariant, caller] = diagnostics.as_slice() else { panic!("{diagnostics:?}") };
    assert_eq!(invariant.code, "E_IMPURE_INVARIANT");
    assert_eq!(caller.code, "E_CAP_MISSING");
    for diagnostic in [invariant, caller] {
        assert_eq!(&source[diagnostic.span.start..diagnostic.span.end], "effect()");
        assert_eq!(diagnostic.details["callee"], "effect");
    }
    let fixed = check(&apply_fix(source, caller));
    assert_eq!(fixed.len(), 1, "{fixed:?}");
    assert_eq!(fixed[0].code, "E_IMPURE_INVARIANT");
}

#[test]
fn fixes_preserve_comments_and_list_separators() {
    for (clause, missing) in [
        (" caps [ // keep the empty list comment\n]", json!(["clock", "log"])),
        (" caps [// keep the opening comment\n  log, // keep the trailing comment\n]", json!(["clock"])),
    ] {
        let source = format!(r#"
extern "C" fn zorn_clock_now_ns() caps [clock] -> u64;
extern "C" fn zorn_log_i64(x: i64) caps [log] -> void;
struct State {{ n: i64 }}
cell c {{ state: State; caps: []; }}
fn c.init() -> State {{ return State {{ n: 0 }}; }}
fn c.step(inout s: State, dt: f64) -> void {{ s.n = cast<i64>(dt); }}
fn caller(){clause} -> u64 {{ return read(); }}
fn read() caps [log, clock] -> u64 {{ zorn_log_i64(0); return zorn_clock_now_ns(); }}
"#);
        let diagnostics = check(&source);
        let [diagnostic] = diagnostics.as_slice() else { panic!("{diagnostics:?}") };
        assert_eq!(diagnostic.code, "E_CAP_MISSING");
        assert_eq!(diagnostic.details["missing_caps"], missing);
        let fixed = apply_fix(&source, diagnostic);
        let reparsed = check(&fixed);
        assert!(reparsed.is_empty(), "{fixed}\n{reparsed:?}");
        for comment in clause.lines().filter_map(|line| line.split_once("//")) {
            assert!(fixed.lines().any(|line| line.split_once("//").is_some_and(|(_, text)| text == comment.1)));
        }
    }
}

#[test]
fn unknown_capabilities_point_at_each_declared_name() {
    let source = r#"
extern "C" fn zorn_sqrt_f64(x: f64) caps [// extern capabilities
    missing_import
] -> f64;
fn unused() caps [missing_function] -> void {}
struct State { n: i64 }
cell c { state: State; caps: [missing_cell]; }
fn c.init() -> State { return State { n: 0 }; }
fn c.step(inout s: State, dt: f64) -> void { s.n = cast<i64>(dt); }
"#;
    let diagnostics = check(source);
    let names: Vec<_> = diagnostics.iter().filter(|diagnostic| diagnostic.code == "E_CAP_UNKNOWN")
        .map(|diagnostic| &source[diagnostic.span.start..diagnostic.span.end]).collect();
    assert_eq!(names, ["missing_import", "missing_function", "missing_cell"]);
}

#[test]
fn missing_capability_without_source_locations_has_no_fix() {
    let source = fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../tests/conformance/check/fail/call-needs-capability.zorn")).unwrap();
    let mut program = ir(&source);
    let FileKind::Program(items) = &mut program.ast.kind else { panic!("expected program") };
    let caller = items.iter_mut().find(|item| matches!(&item.kind,
        ItemKind::Function(function) if function.signature.name.name == "log_value")).unwrap();
    caller.cap_locations = None;
    let diagnostics = check_capabilities(&program, Platform::base());
    let [diagnostic] = diagnostics.as_slice() else { panic!("{diagnostics:?}") };
    assert_eq!(diagnostic.code, "E_CAP_MISSING");
    assert!(diagnostic.fixes.is_empty());
}
