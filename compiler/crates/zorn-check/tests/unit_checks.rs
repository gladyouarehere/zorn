use zorn_check::{CheckedUnit, Options, Platform, UnitKind, check_call_eval, check_eval, check_exec, check_parameterized_eval, check_program};
use zorn_ir::ProgramIr;
use zorn_syntax::{Diagnostic, diag::Severity, parse_program};

const CELL: &str = r#"
struct Pair { n: i64, ok: bool }
enum Mode { Idle, Running }
struct Root { n: i64, pair: Pair, pool: Arena<i64>, pick: Option<Handle<i64>> }
cell c { state: Root; caps: [log]; }
fn c.init() -> Root {
    return Root { n: 1, pair: Pair { n: 7, ok: true }, pool: arena_new(), pick: None };
}
fn c.step(inout s: Root, _dt: f64) -> void { s.n += 1; }
fn c.peek(in s: Root) -> i64 { return s.n; }
fn c.peek_adjusted(in s: Root, inout adjustment: i64) -> i64 {
    adjustment += s.n;
    return adjustment;
}
fn c.bump(inout s: Root) -> i64 { s.n += 1; return s.n; }
fn c.parameterized(in s: Root, x: i64, y: u64) -> bool { return x < s.n && y > 0; }
fn c.effectful(in s: Root, x: i64) caps [log] -> i64 { note(x); return s.n; }
fn mix(inout x: i64, in y: i64) -> void { x += y; }
fn twice(x: i64) -> i64 { return x * 2; }
fn wrapping_helper() -> i64 { return 1; }
fn private_arena() -> usize {
    let mut local: Arena<i64> = arena_new();
    let _h = arena_alloc(inout local, 1);
    return arena_len(in local);
}
fn take_big(in bytes: [u8; 65537]) -> u8 { return bytes[0]; }
extern "C" fn zorn_floor_f64(x: f64) -> f64;
extern "C" fn zorn_clock_now_ns() caps [clock] -> u64;
extern "C" fn zorn_log_i64(x: i64) caps [log] -> void;
extern "C" fn zorn_log_str(in text: str) caps [log] -> void;
fn timestamp() caps [clock] -> u64 { return zorn_clock_now_ns(); }
fn note(x: i64) caps [log] -> void { zorn_log_i64(x); }
"#;

fn live() -> ProgramIr {
    let (ast, diagnostics) = parse_program(CELL, "live.zorn");
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    let (mut ir, diagnostics) = zorn_ir::lower(ast.unwrap());
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    let diagnostics = check_program(&mut ir, Platform::base(), &Options::default());
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    ir
}

fn reject(result: Result<CheckedUnit, Vec<Diagnostic>>, file: &str, code: &str) -> Diagnostic {
    let diagnostics = result.unwrap_err();
    let errors: Vec<_> = diagnostics.iter().filter(|d| d.severity == Severity::Error).collect();
    assert_eq!(errors.iter().map(|d| (d.span.file.as_ref(), d.code)).collect::<Vec<_>>(), [(file, code)], "{diagnostics:?}");
    errors[0].clone()
}

#[test]
fn eval_resolves_live_state_copy_values_functions_and_pure_imports() {
    let live = live();
    for (src, ty) in [
        ("state.n * 2", "i64"), ("state.pair.ok", "bool"), ("state.pair", "Pair"),
        ("Some(state.pair)", "Option<Pair>"), ("[state.n; 2]", "[i64; 2]"),
        ("Mode::Idle", "Mode"), ("state.pick", "Option<Handle<i64>>"),
        ("unwrap(state.pick)", "Handle<i64>"), ("arena_len(in state.pool)", "usize"),
        ("twice(c.peek(in state))", "i64"), ("zorn_floor_f64(1.5)", "f64"),
        ("private_arena()", "usize"), ("wrapping_helper()", "i64"),
    ] {
        let unit = check_eval(&live, src).unwrap_or_else(|d| panic!("{src}: {d:?}"));
        assert_eq!(unit.kind(), UnitKind::Eval);
        assert_eq!(unit.result_type(), Some(ty), "{src}");
    }
    let unit = check_eval(&live, "Some(state.pair)").unwrap();
    assert!(unit.expression_types().iter().map(Option::as_deref).eq([Some("Option<Pair>"), Some("Pair"), Some("Root")]));
    assert!(unit.new_types()["Option<Pair>"].copy);
}

#[test]
fn eval_refuses_effectful_calls_state_mutation_and_owned_results() {
    let live = live();
    for (src, callee) in [("zorn_clock_now_ns()", "zorn_clock_now_ns"), ("Some(timestamp())", "timestamp")] {
        let d = reject(check_eval(&live, src), "<eval>", "E_IMPURE_EVAL");
        assert_eq!(d.details["callee"], callee);
    }
    for src in ["c.bump(inout state)", "arena_alloc(inout state.pool, 1)"] {
        let d = reject(check_eval(&live, src), "<eval>", "E_IMPURE_EVAL");
        assert_eq!(d.details["binding"], "state");
        assert!(src[d.span.start..].starts_with("inout"));
    }
    for (src, ty) in [("state.pool", "Arena<i64>"), ("state", "Root")] {
        let d = reject(check_eval(&live, src), "<eval>", "E_EVAL_RESULT_NOT_COPY");
        assert_eq!(d.details["type"], ty);
        assert!(d.details["hint"].as_str().unwrap().contains("state --path"));
    }
    reject(check_eval(&live, "c.peek(state)"), "<eval>", "E_ARG_MODE_MISMATCH");
    reject(check_eval(&live, "take_big(in [0u8; 65537])"), "<eval>", "E_FRAME_TOO_LARGE");
}

#[test]
fn exec_checks_state_access_ownership_borrows_and_capability_ceiling() {
    let live = live();
    let unit = check_exec(&live, r#"state.n = 5; c.bump(inout state); note(state.n); zorn_log_str(in "a\0b");"#, None).unwrap();
    assert_eq!(unit.kind(), UnitKind::Exec);
    assert_eq!(unit.result_type(), None);

    let d = reject(check_exec(&live, "let _stamp = timestamp();", None), "<exec>", "E_CAP_MISSING");
    assert_eq!(d.details["missing_caps"], serde_json::json!(["clock"]));
    assert_eq!(d.details["allowed_caps"], serde_json::json!(["log"]));
    for (src, code) in [
        ("let _owned = move state;", "E_PARTIAL_MOVE"),
        ("let _copy = state.pool;", "E_NOT_COPY"),
        ("let tmp: Arena<i64> = arena_new(); let _moved = move tmp; let _len = arena_len(in tmp);", "E_USE_AFTER_MOVE"),
        ("mix(inout state.n, in state.n);", "E_ALIAS_CONFLICT"),
        ("let n = state.n; n = 5;", "E_MUTATE_IN"),
        ("continue;", "E_BREAK_OUTSIDE_LOOP"),
    ] {
        reject(check_exec(&live, src, None), "<exec>", code);
    }
}

#[test]
fn exec_returns_one_copy_type_on_all_paths() {
    let live = live();
    let src = "if state.pair.ok { return Some([1, 2]); } else { return None; }";
    let unit = check_exec(&live, src, Some("\n Option< [u8; 2] > // result\n")).unwrap();
    assert_eq!(unit.result_type(), Some("Option<[u8; 2]>"));
    assert!(unit.new_types()["Option<[u8; 2]>"].copy);
    for (src, ty, code) in [
        ("if state.pair.ok { return 1; }", Some("i64"), "E_MISSING_RETURN"),
        ("return;", Some("i64"), "E_TYPE_MISMATCH"),
        ("return false;", Some("i64"), "E_TYPE_MISMATCH"),
        ("return 1;", None, "E_TYPE_MISMATCH"),
        ("return 0;", Some("Arena<i64>"), "E_NOT_COPY"),
        ("return 0;", Some("Root"), "E_NOT_COPY"),
        ("return 0;", Some("Option<Arena<i64>>"), "E_OPTION_ELEM_NOT_COPY"),
        ("return 0;", Some("Handle<Missing>"), "E_UNKNOWN_TYPE"),
        ("return 0;", Some("str"), "E_STR_NOT_STORABLE"),
        ("return 0;", Some("[u8; 0]"), "E_ARRAY_LEN_ZERO"),
        ("return 0;", Some("[i64; 4294967295]"), "E_TARGET_UNSUPPORTED"),
        ("return 0;", Some("[u8; 256u8]"), "E_LITERAL_RANGE"),
        ("return 0;", Some("[u8; 0u8]"), "E_ARRAY_LEN_ZERO"),
        ("return 0;", Some("[u8; 4294967296]"), "E_TARGET_UNSUPPORTED"),
        ("let b = [0u8; 256u8]; return 0;", Some("i64"), "E_LITERAL_RANGE"),
        ("let b = [0u8; 4294967296]; return 0;", Some("i64"), "E_TARGET_UNSUPPORTED"),
        ("return 0;", Some(""), "E_PARSE_UNEXPECTED_TOKEN"),
        ("return 0;", Some("void"), "E_PARSE_UNEXPECTED_TOKEN"),
        ("return 0;", Some("i64, injected: i64"), "E_PARSE_UNEXPECTED_TOKEN"),
        ("return 0;", Some("i64 } struct Injected { value: i64"), "E_PARSE_UNEXPECTED_TOKEN"),
    ] {
        reject(check_exec(&live, src, ty), "<exec>", code);
    }

    let src = "let mut tmp: Arena<u16> = arena_new(); let _h = arena_alloc(inout tmp, 1); return arena_len(in tmp);";
    let unit = check_exec(&live, src, Some("usize")).unwrap();
    assert!(!unit.new_types()["Arena<u16>"].copy);
    assert_eq!(unit.drops().jumps[&src.find("return").unwrap()], ["tmp"]);
}

#[test]
fn call_eval_wrapper_can_mutate_private_locals_but_not_state() {
    let live = live();
    let unit = check_call_eval(&live, "let mut n = 3; return c.peek_adjusted(in state, inout n);", "i64").unwrap();
    assert_eq!(unit.kind(), UnitKind::Eval);
    assert_eq!(unit.result_type(), Some("i64"));
    reject(check_call_eval(&live, "state.n = 4; return state.n;", "i64"), "<eval>", "E_IMPURE_EVAL");
    reject(check_call_eval(&live, "note(state.n); return state.n;", "i64"), "<eval>", "E_IMPURE_EVAL");
}

#[test]
fn errors_use_submitted_source_locations() {
    let live = live();
    for (src, code, text, col) in [
        ("// café\n  state.missing", "E_UNKNOWN_FIELD", "missing", 9),
        ("\n[0u64; 536870912]", "E_TARGET_UNSUPPORTED", "[0u64; 536870912]", 1),
        ("// café\n  state.n = 4", "E_PARSE_UNEXPECTED_TOKEN", "=", 11),
    ] {
        let d = reject(check_eval(&live, src), "<eval>", code);
        assert_eq!((d.span.line, d.span.col, &src[d.span.start..d.span.end]), (2, col, text));
    }
    let src = "state.n = 1;\n  state.n = false;";
    let d = reject(check_exec(&live, src, None), "<exec>", "E_TYPE_MISMATCH");
    assert_eq!((d.span.line, d.span.col, &src[d.span.start..d.span.end]), (2, 13, "false"));
    let src = "state.n = 2;\n// café\0 tail";
    let d = reject(check_exec(&live, src, None), "<exec>", "E_LEX_UNEXPECTED_CHAR");
    assert_eq!((d.span.line, d.span.col, &src[d.span.start..d.span.end]), (2, 8, "\0"));
    let d = reject(check_exec(&live, "state.n = 1", None), "<exec>", "E_PARSE_UNEXPECTED_TOKEN");
    assert_eq!((d.span.line, d.span.col), (1, 12));
    let d = reject(check_exec(&live, "return 1;", Some("// café\n Missing")), "<exec>", "E_UNKNOWN_TYPE");
    assert_eq!((d.span.line, d.span.col), (2, 2));
}

#[test]
fn parameterized_eval_checks_direct_pure_entry_and_argument_types() {
    let live = live();
    let params = vec![("arg0".into(), "i64".into()), ("arg1".into(), "u64".into())];
    let unit = check_parameterized_eval(&live, "c.parameterized(in state, arg0, arg1)", &params).unwrap();
    assert_eq!(unit.parameters(), params);
    assert_eq!(unit.result_type(), Some("bool"));
    for source in ["c.parameterized(in state, arg1, arg0)", "c.parameterized(in state, arg0 + 1, arg1)",
        "c.parameterized(in state, arg0, arg1) // injected", "other.parameterized(in state, arg0, arg1)"] {
        assert!(check_parameterized_eval(&live, source, &params).is_err(), "{source}");
    }
    assert!(check_parameterized_eval(&live, "c.parameterized(in state, arg0, arg1)",
        &[("arg0".into(), "u64".into()), ("arg1".into(), "i64".into())]).is_err());
    assert!(check_parameterized_eval(&live, "c.parameterized(in state, arg0, arg1)",
        &[("arg0".into(), "i64".into()), ("arg0".into(), "u64".into())]).is_err());
    let too_many = (0..129).map(|i| (format!("arg{i}"), "i64".into())).collect::<Vec<_>>();
    let diagnostics = check_parameterized_eval(&live, "c.effectful(in state, arg0)", &too_many).unwrap_err();
    assert_eq!(diagnostics[0].details["limit"], 128);
    assert!(check_parameterized_eval(&live, "c.effectful(in state, arg0)", &[("arg0".into(), "i64".into())]).is_err());
}
