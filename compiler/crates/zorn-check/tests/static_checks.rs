//! Static checks of complete programs: accepted programs, one rejected neighbor per diagnostic
//! with its exact position and fix, and the building blocks used by later verifiers.
use zorn_check::{Access, Binding, Effects, MigrateContext, Options, Platform, Purity, Scope, check_body, check_expr, check_program};
use zorn_ir::ProgramIr;
use zorn_syntax::{Diagnostic, diag::Severity, parse_expr, parse_program, parse_stmts};

/// A minimal cell appended after each snippet so that line numbers in the snippet are unchanged.
const CELL: &str = "
struct S { n: i64 }
cell c { state: S; caps: []; }
fn c.init() -> S { return S { n: 0 }; }
fn c.step(inout s: S, dt: f64) -> void { s.n = cast<i64>(dt); }
";

fn lower(src: &str) -> ProgramIr {
    let (program, parsed) = parse_program(src, "test.zorn");
    assert!(parsed.is_empty(), "parse: {parsed:?}\n{src}");
    let (ir, lowered) = zorn_ir::lower(program.unwrap());
    assert!(lowered.is_empty(), "lower: {lowered:?}\n{src}");
    ir
}

fn check_full(src: &str) -> (ProgramIr, Vec<Diagnostic>) {
    let mut ir = lower(src);
    let diagnostics = check_program(&mut ir, Platform::base(), &Options::default());
    (ir, diagnostics)
}

fn check(snippet: &str) -> Vec<Diagnostic> { check_full(&format!("{snippet}{CELL}")).1 }

fn errors(diagnostics: &[Diagnostic]) -> Vec<&Diagnostic> {
    diagnostics.iter().filter(|d| d.severity == Severity::Error).collect()
}

fn at(d: &Diagnostic) -> String { format!("{} @ {}:{}", d.code, d.span.line, d.span.col) }

/// Apply every edit of a diagnostic's fix set, the latest first.
fn apply(src: &str, d: &Diagnostic) -> String {
    let mut fixes = d.fixes.clone();
    fixes.sort_by_key(|f| std::cmp::Reverse(f.span.start));
    let mut out = src.to_string();
    for fix in fixes { out.replace_range(fix.span.start..fix.span.end, &fix.replacement); }
    out
}

/// A complete program that must check without errors; its elaborated IR must finalize.
fn accept(src: &str) -> ProgramIr {
    let (ir, diagnostics) = check_full(src);
    assert!(errors(&diagnostics).is_empty(), "{:?}\n{src}", diagnostics.iter().map(at).collect::<Vec<_>>());
    assert!(ir.expression_types.iter().all(Option::is_some), "unfilled expression type slot\n{src}");
    zorn_ir::finalize(&ir, None).unwrap_or_else(|e| panic!("finalize: {e}\n{src}"));
    let back = zorn_ir::parse(&zorn_ir::emit(&ir).unwrap()).unwrap();
    assert_eq!(zorn_ir::emit(&back).unwrap(), zorn_ir::emit(&ir).unwrap());
    ir
}

const COUNTER: &str = include_str!("../../zorn-syntax/tests/fmt/counter.zorn");

#[test]
fn counter_checks_and_elaborates() {
    let ir = accept(COUNTER);
    assert!(ir.expression_types.contains(&Some("i64".into())));
    assert!(ir.drops.contains_key("counter.step"));
}

#[test]
fn arenas_handles_options_and_every_builtin() {
    let ir = accept(&format!("{}{CELL}", r#"
struct Node { value: i64, next: Option<Handle<Node>> }
fn builtins(inout pool: Arena<Node>, x: u8) -> i64 {
    let h = arena_alloc(inout pool, Node { value: 1, next: None });
    let alive = arena_contains(in pool, h);
    let n = arena_len(in pool);
    let got: Option<Node> = arena_get(in pool, h);
    let first = unwrap(got);
    let fallback = unwrap_or(arena_get(in pool, h), Node { value: 0, next: None });
    let freed = arena_free(inout pool, h);
    let none: Option<i64> = None;
    let w = wrapping_add(x, 200) + wrapping_sub(1, x) + wrapping_mul(x, x);
    let mut owned: Arena<i64> = arena_new();
    let mut other: Arena<i64> = arena_new();
    swap(inout owned, inout other);
    for k in handles(in owned) { let _v = owned[k]; }
    if alive && freed && is_some(got) && is_none(none) && n > 0 && w > 0 {
        return first.value + fallback.value + cast<i64>(n);
    }
    return 0;
}
"#));
    assert!(ir.types.contains_key("Option<Node>"));
    let plan = &ir.drops["builtins"];
    assert!(plan.jumps.values().any(|names| names == &["other".to_string(), "owned".to_string()]), "{plan:?}");
}

#[test]
fn sequences_infer_from_storage_and_transfer_owned_elements() {
    accept(&format!("{}{CELL}", r#"
struct Bag { rows: Seq<Seq<Bytes>>, counts: Seq<u8> }
enum Result { Buffer(Seq<Bytes>), Empty }
fn fresh() -> Seq<Bytes> { return seq_new(); }
fn replace(inout b: Bag) -> Result {
    b.counts = seq_new();
    seq_push(inout b.counts, 7);
    for i in 0..seq_len(in b.counts) {
        assert seq_get(in b.counts, i) == 7;
    }
    seq_push(inout b.rows, seq_new());
    seq_push(inout b.rows, fresh());
    let mut row = seq_remove(inout b.rows, 0);
    let value = bytes_new();
    seq_push(inout row, move value);
    assert bytes_len(in seq_remove(inout row, 0)) == 0;
    return Result::Buffer(move row);
}
fn bag() -> Bag { return Bag { rows: seq_new(), counts: seq_new() }; }
"#));
}

#[test]
fn sequences_reject_wrong_elements_and_overlapping_mutations() {
    for (body, expected) in [
        ("let s = seq_new();", "E_TYPE_ANNOTATION_NEEDED"),
        ("let mut s: Seq<u8> = seq_new(); seq_push(inout s, 1i64);", "E_TYPE_MISMATCH"),
        ("let s: Seq<u8> = seq_new(); let x = seq_get(in s, 0u8);", "E_TYPE_MISMATCH"),
        ("let s: Seq<Bytes> = seq_new(); let x = seq_get(in s, 0);", "E_PARTIAL_MOVE"),
        ("let mut s: Seq<Bytes> = seq_new(); let b = bytes_new(); seq_push(inout s, b);", "E_MOVE_REQUIRED"),
        ("let s: Seq<u8> = seq_new(); let x = seq_remove(inout s, 0);", "E_MUTATE_IN"),
        ("let s: Seq<u8> = seq_new(); let x = s[0u8];", "E_TYPE_MISMATCH"),
        ("let mut s: Seq<Bytes> = seq_new(); seq_push(inout s, seq_remove(inout s, 0));", "E_ALIAS_CONFLICT"),
        ("let mut s: Seq<usize> = seq_new(); let x = seq_get(in s, seq_remove(inout s, 0));", "E_ALIAS_CONFLICT"),
        ("let mut s: Seq<Bytes> = seq_new(); let b = bytes_new(); seq_push(inout s, move b); let n = bytes_len(in b);", "E_USE_AFTER_MOVE"),
    ] {
        let diagnostics = check(&format!("fn f() -> void {{ {body} }}"));
        assert_eq!(errors(&diagnostics).iter().map(|d| d.code).collect::<Vec<_>>(), [expected], "{body}\n{diagnostics:?}");
    }
}

#[test]
fn disjoint_field_inout_for_and_match_forms_externs_and_owned_moves() {
    accept(&format!("{}{CELL}", r#"
struct Pair { left: i64, right: i64 }
struct Pool { items: Arena<i64>, spare: Arena<i64> }
enum Mode { Idle, Busy, Done }
extern "C" fn zorn_sqrt_f64(x: f64) -> f64;
extern "C" fn zorn_log_str(in msg: str) caps [log] -> void;
fn pair(inout a: i64, inout b: i64) -> void { a = b; }
fn consume(move a: Arena<i64>) -> usize { return arena_len(in a); }
fn disjoint(inout p: Pair, inout pools: Pool) -> void {
    pair(inout p.left, inout p.right);
    swap(inout pools.items, inout pools.spare);
}
fn forms(m: Mode, o: Option<i64>) caps [log] -> f64 {
    let mut total = 0;
    for i in 0..10 { total += i; }
    match m {
        Mode::Idle => { total += 1; }
        Mode::Busy => { total += 2; }
        _ => {}
    }
    match o {
        Some(v) => { total += v; }
        None => { zorn_log_str(in "none"); }
    }
    return zorn_sqrt_f64(cast<f64>(total));
}
fn owned() -> usize {
    let a: Arena<i64> = arena_new();
    let b = move a;
    let mut c: Arena<i64> = arena_new();
    let mut d: Arena<i64> = arena_new();
    swap(inout c, inout d);
    return consume(move b) + arena_len(in c) + arena_len(in d);
}
"#));
}

#[test]
fn while_predicate_may_borrow_but_not_consume_an_outer_owner() {
    let base = format!("fn consume(move a: Arena<i64>) -> usize {{ return arena_len(in a); }}{CELL}");
    let live = accept(&base);
    for (predicate, consumes) in [("consume(move a)", true), ("arena_len(in a)", false)] {
        let body = format!("let a: Arena<i64> = arena_new(); while {predicate} > 0 {{}}");
        let program = format!("{base}\nfn f() -> void {{ {body} }}");
        let (_, diagnostics) = check_full(&program);
        let unit = zorn_check::check_exec(&live, &body, None);
        if consumes {
            for (src, diagnostics) in [(&program, diagnostics), (&body, unit.unwrap_err())] {
                let errs = errors(&diagnostics);
                assert_eq!(errs.iter().map(|d| d.code).collect::<Vec<_>>(), ["E_MOVE_IN_LOOP"]);
                assert_eq!(&src[errs[0].span.start..errs[0].span.end], "move a");
            }
        } else {
            assert!(errors(&diagnostics).is_empty(), "{diagnostics:?}");
            unit.unwrap();
        }
    }
}

#[test]
fn variant_and_call_diagnostics_use_authored_token_spans() {
    let cases = [
        ("enum E { A(i64) }\nfn f() -> E { return E // é\n:: Missing(1); }", "E_UNKNOWN_VARIANT", "Missing"),
        ("enum E { A }\nfn f() -> E { return (E // é\n:: Missing); }", "E_UNKNOWN_VARIANT", "Missing"),
        ("enum E { A }\nfn f() -> E { return E  ::  Missing; }", "E_UNKNOWN_VARIANT", "Missing"),
        ("pub enum m::E { A(i64) }\nfn f() -> m::E { return m // é\n:: E // é\n:: Missing(1); }", "E_UNKNOWN_VARIANT", "Missing"),
        ("enum E { A }\nfn f(x: E) -> void { match x { E // é\n:: Missing => {}, _ => {} } }", "E_UNKNOWN_VARIANT", "Missing"),
        ("enum E { A(i64) }\nfn f(x: E) -> void { match x { E // é\n:: Missing(y) => {}, _ => {} } }", "E_UNKNOWN_VARIANT", "Missing"),
        ("pub enum m::E { A }\nfn f(x: m::E) -> void { match x { m // é\n:: E // é\n:: Missing => {}, _ => {} } }", "E_UNKNOWN_VARIANT", "Missing"),
        ("enum E { A }\nstruct Cb { target: E }\nfn f(in cb: Cb) -> void dispatch cb.target { E // é\n:: Missing => helper }", "E_UNKNOWN_VARIANT", "Missing"),
        ("enum E { A }\nfn f(x: E) -> void { match x { E // é\n:: A(y) => {}, _ => {} } }", "E_VARIANT_PAYLOAD", "E // é\n:: A"),
        ("enum E { A(i64) }\nfn f(x: E) -> void { match x { E // é\n:: A => {}, _ => {} } }", "E_VARIANT_PAYLOAD", "E // é\n:: A"),
        ("enum E { A }\nenum F { A }\nfn f(x: E) -> void { match x { F // é\n:: A => {} } }", "E_TYPE_MISMATCH", "F // é\n:: A"),
        ("fn f() -> void { missing // é\n:: func(); }", "E_UNKNOWN_NAME", "missing // é\n:: func"),
        ("fn f() -> i64 { return missing // é\n:: func(1, 2); }", "E_UNKNOWN_NAME", "missing // é\n:: func"),
        ("fn f() -> i64 { return (missing // é\n:: func()); }", "E_UNKNOWN_NAME", "missing // é\n:: func"),
        ("fn f() -> void { exit // é\n(0); }", "E_EXIT_OUTSIDE_MAIN", "exit"),
        ("fn f() -> void { missing // é\n:: func(1,); }", "E_UNKNOWN_NAME", "missing // é\n:: func"),
    ];
    for (source, code, expected) in cases {
        let diagnostics = check(source);
        let diagnostic = diagnostics.iter().find(|d| d.code == code).unwrap_or_else(|| panic!("{code}: {diagnostics:?}"));
        let span = &diagnostic.span;
        assert_eq!(&source[span.start..span.end], expected, "{code}: {source}");
        let coordinates = |offset| {
            let before = &source[..offset];
            (before.bytes().filter(|&b| b == b'\n').count() + 1, before.rsplit('\n').next().unwrap().chars().count() + 1)
        };
        assert_eq!((span.line, span.col), coordinates(span.start), "{code}: {source}");
        assert_eq!((span.end_line, span.end_col), coordinates(span.end), "{code}: {source}");
    }
}

#[test]
fn unknown_field_diagnostics_identify_the_field_token() {
    let cases = [
        (include_str!("../../zorn-fuzz/corpus/check/field-doc-comment-across-lines.zorn"),
            "mmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmm"),
        ("struct S { n: i64 }\nfn f(s: S) -> void {\n    assert(s.m/// d\n);\n}", "m"),
        ("struct S { n: i64 }\nfn f(s: S) -> void { assert(((s.m/// d\n))); }", "m"),
        ("struct S { n: i64 }\nfn f(s: S) -> void { assert((s./// café\nmissing/// d\n)); }", "missing"),
        ("struct S { n: i64 }\nfn f(s: S) -> void { assert((s.n.missing/// d\n)); }", "missing"),
        ("struct S { n: i64 }\nfn f(s: S) -> void { assert s.m; }", "m"),
        ("struct S { n: i64 }\nfn f(s: S) -> bool { return (s.missing); }", "missing"),
    ];
    for (source, field) in cases {
        let (_, diagnostics) = check_full(source);
        let found: Vec<_> = diagnostics.iter().filter(|d| d.code == "E_UNKNOWN_FIELD").collect();
        assert_eq!(found.len(), 1, "{diagnostics:?}\n{source}");
        let span = &found[0].span;
        assert_eq!(&source[span.start..span.end], field, "{source}");
        let coordinates = |offset| {
            let before = &source[..offset];
            (before.bytes().filter(|&b| b == b'\n').count() + 1, before.rsplit('\n').next().unwrap().chars().count() + 1)
        };
        assert_eq!((span.line, span.col), coordinates(span.start), "{source}");
        assert_eq!((span.end_line, span.end_col), coordinates(span.end), "{source}");
    }
}

/// One rejected neighbor per diagnostic: (snippet, expected `CODE @ line:col`, fix applies).
const NEGATIVE: &[(&str, &str, bool)] = &[
    ("fn f(x: u8, y: i8) -> u8 {\n    return x + y;\n}", "E_TYPE_MISMATCH @ 2:16", true),
    ("fn f() -> i64 {\n    let x = 1;\n    return move x;\n}", "E_TYPE_MISMATCH @ 3:12", true),
    ("fn f() -> void {\n    let _a = None;\n}", "E_TYPE_ANNOTATION_NEEDED @ 2:14", false),
    ("fn f() -> bool {\n    return cast<bool>(1);\n}", "E_CAST_INVALID @ 2:12", false),
    ("fn f() -> i64 {\n    return missing;\n}", "E_UNKNOWN_NAME @ 2:12", false),
    ("enum Mode { Ready, Done }\nfn f() -> Mode {\n    return Mode::Missing;\n}", "E_UNKNOWN_VARIANT @ 3:18", false),
    ("struct P { x: i64 }\nfn f(p: P) -> i64 {\n    return p.y;\n}", "E_UNKNOWN_FIELD @ 3:14", false),
    ("struct P { x: i64, y: i64 }\nfn f() -> P {\n    return P { x: 1 };\n}", "E_MISSING_FIELD @ 3:12", false),
    ("struct P { x: i64 }\nfn f() -> P {\n    return P { x: 1, x: 2 };\n}", "E_DUPLICATE_FIELD @ 3:22", false),
    ("fn g(x: i64) -> i64 {\n    return x;\n}\nfn f() -> i64 {\n    return g();\n}", "E_ARG_COUNT @ 5:12", false),
    ("fn g(in x: i64) -> i64 {\n    return x;\n}\nfn f() -> i64 {\n    let v = 1;\n    return g(v);\n}", "E_ARG_MODE_MISMATCH @ 6:14", true),
    ("fn g(x: i64) -> i64 {\n    return x;\n}\nfn f() -> i64 {\n    let v = 1;\n    return g(in v);\n}", "E_ARG_MODE_MISMATCH @ 6:14", true),
    ("fn g(inout x: i64) -> void {\n    x = 1;\n}\nfn f() -> void {\n    let mut v = 1;\n    g(in v);\n}", "E_ARG_MODE_MISMATCH @ 6:7", true),
    ("enum Mode { Ready, Done }\nfn f(m: Mode) -> void {\n    match m {\n        Mode::Ready => {}\n    }\n}", "E_MATCH_NOT_EXHAUSTIVE @ 3:5", false),
    ("fn f(o: Option<i64>) -> void {\n    match o {\n        Some(_a) => {}\n        Some(_b) => {}\n        None => {}\n    }\n}", "E_MATCH_DUPLICATE_ARM @ 4:9", false),
    ("fn f(x: i64) -> i64 {\n    return x / 0;\n}", "E_DIV_ZERO_CONST @ 2:16", false),
    ("fn f(a: [i64; 2]) -> i64 {\n    return a[2];\n}", "E_INDEX_OOB_CONST @ 2:14", false),
    ("fn f() -> u8 {\n    return 256;\n}", "E_LITERAL_RANGE @ 2:12", false),
    ("fn f() -> i8 {\n    return -129;\n}", "E_LITERAL_RANGE @ 2:12", false),
    ("struct P { x: i64 }\nfn f(p: P) -> P {\n    return P { ..p };\n}", "E_MIGRATE_ONLY_SYNTAX @ 3:16", false),
    ("fn f(_a: Arena<i64>) -> void {\n}", "E_NOT_COPY @ 1:10", false),
    ("fn f() -> usize {\n    let a: Arena<i64> = arena_new();\n    let b = a;\n    return arena_len(in b);\n}", "E_MOVE_REQUIRED @ 3:13", true),
    ("fn f() -> usize {\n    let a: Arena<i64> = arena_new();\n    let _b = move a;\n    return arena_len(in a);\n}", "E_USE_AFTER_MOVE @ 4:25", false),
    ("struct O { data: Arena<i64> }\nfn f(move o: O) -> Arena<i64> {\n    return move o.data;\n}", "E_PARTIAL_MOVE @ 3:12", false),
    ("fn consume(move a: Arena<i64>) -> usize {\n    return arena_len(in a);\n}\nfn f(flag: bool) -> void {\n    let a: Arena<i64> = arena_new();\n    if flag {\n        consume(move a);\n    }\n}", "E_CONDITIONAL_MOVE @ 6:5", false),
    ("fn consume(move a: Arena<i64>) -> usize {\n    return arena_len(in a);\n}\nfn f(flag: bool) -> void {\n    let a: Arena<i64> = arena_new();\n    while flag {\n        consume(move a);\n    }\n}", "E_MOVE_IN_LOOP @ 7:17", false),
    ("fn f() -> i64 {\n    let x = 1;\n    x = 2;\n    return x;\n}", "E_MUTATE_IN @ 3:5", true),
    ("fn f(in x: i64) -> void {\n    x = 2;\n}", "E_MUTATE_IN @ 2:5", false),
    ("fn pair(inout a: i64, inout b: i64) -> void {\n    a = b;\n}\nfn f() -> void {\n    let mut n = 1;\n    pair(inout n, inout n);\n}", "E_ALIAS_CONFLICT @ 6:19", false),
    ("struct P { x: i64 }\nfn bump(inout x: i64) -> i64 {\n    x += 1;\n    return x;\n}\nfn add(in a: i64, b: i64) -> i64 {\n    return a + b;\n}\nfn f(inout p: P) -> i64 {\n    return add(in p.x, bump(inout p.x));\n}", "E_ALIAS_CONFLICT @ 10:29", true),
    ("fn swap() -> void {\n}", "E_RESERVED_NAME @ 1:4", false),
    ("fn f(n: i64) -> i64 {\n    let n = 1;\n    return n;\n}", "E_SHADOW @ 2:9", false),
    ("fn f(_a: [u8; 65537]) -> void {\n}", "E_FRAME_TOO_LARGE @ 1:4", false),
    ("extern \"C\" fn zorn_log_i64(x: i64) caps [log] -> void;\nfn f() caps [log] -> void {\n    zorn_log_i64(\"hi\");\n}", "E_STR_NOT_STORABLE @ 3:18", false),
    ("fn f(x: i64) -> i64 {\n    return x / cast<i64>(0u8);\n}", "E_DIV_ZERO_CONST @ 2:16", false),
    ("fn f(x: u8) -> u8 {\n    return x % truncate<u8>(256u16);\n}", "E_DIV_ZERO_CONST @ 2:16", false),
    ("fn f(x: i8) -> i8 {\n    return x / (truncate<i8>(255u16) + 1i8);\n}", "E_DIV_ZERO_CONST @ 2:16", false),
    ("fn f(a: [i64; 2]) -> i64 {\n    return a[cast<usize>(1u8 << 1)];\n}", "E_INDEX_OOB_CONST @ 2:14", false),
    ("fn f(a: [i64; 2]) -> i64 {\n    return a[truncate<usize>(-1i8)];\n}", "E_INDEX_OOB_CONST @ 2:14", false),
    ("fn f(a: [i64; 2]) -> i64 {\n    return a[cast<usize>(truncate<u8>(258))];\n}", "E_INDEX_OOB_CONST @ 2:14", false),
    ("fn f(x: u8) -> u8 {\n    return x / cast<u8>(false);\n}", "E_DIV_ZERO_CONST @ 2:16", false),
    ("fn f(x: u8) -> u8 {\n    return x / cast<u8>(-0.75);\n}", "E_DIV_ZERO_CONST @ 2:16", false),
    ("fn f(a: [i64; 1]) -> i64 {\n    return a[cast<usize>(true)];\n}", "E_INDEX_OOB_CONST @ 2:14", false),
    ("fn f(a: [i64; 2]) -> i64 {\n    return a[cast<usize>(1.999999999f32)];\n}", "E_INDEX_OOB_CONST @ 2:14", false),
    ("fn f(x: i8) -> i8 {\n    return x % wrapping_add(-1i8, 1i8);\n}", "E_DIV_ZERO_CONST @ 2:16", false),
    ("fn f(x: u64) -> u64 {\n    return x / (wrapping_mul(18446744073709551615u64, 18446744073709551615u64) - 1);\n}", "E_DIV_ZERO_CONST @ 2:16", false),
];

#[test]
fn every_diagnostic_has_its_position_and_its_fix_removes_it() {
    let mut failures = Vec::new();
    for &(snippet, expected, fixable) in NEGATIVE {
        let diagnostics = check(snippet);
        let errs = errors(&diagnostics);
        let found: Vec<_> = errs.iter().map(|d| at(d)).collect();
        if found != [expected] {
            failures.push(format!("{expected}: found {found:?}\n{snippet}"));
            continue;
        }
        let d = errs[0];
        assert!(d.details.is_object(), "{expected}: details must be an object");
        assert_eq!(!d.fixes.is_empty(), fixable, "{expected}: fixes {:?}", d.fixes);
        if fixable {
            let fixed = apply(snippet, d);
            let after: Vec<_> = errors(&check(&fixed)).iter().map(|d| at(d)).collect();
            if !after.is_empty() { failures.push(format!("{expected}: after fix {after:?}\n{fixed}")); }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

#[test]
fn dynamic_or_trapping_integer_conversions_are_not_constant_values() {
    let diagnostics = check("
        fn div(x: u8, y: u16) -> u8 { return x / truncate<u8>(y); }
        fn index(a: [i64; 2], i: u8) -> i64 { return a[cast<usize>(i)]; }
        fn cast_trap(x: u8) -> u8 { return x / cast<u8>(256u16); }
        fn operand_trap(x: u64) -> u64 { return x / cast<u64>((255u8 + 1) & 0); }
        fn float_range(x: u64) -> u64 { return x / cast<u64>(18446744073709551616.0); }
        fn float_index(a: [i64; 2]) -> i64 { return a[cast<usize>(1.999999999f64)]; }
        fn in_bounds(a: [i64; 2]) -> i64 { return a[cast<usize>(truncate<u8>(257))]; }
    ");
    assert!(errors(&diagnostics).is_empty(), "{diagnostics:?}");
}

#[test]
fn alias_conflict_details_identify_both_overlapping_places() {
    let diagnostics = check("fn f(inout whole: S, in part: i64) -> void { whole.n = part; }
        fn caller(inout data: S) -> void { f(inout data, in data.n); }");
    let errs = errors(&diagnostics);
    let [error] = errs.as_slice() else { panic!("{diagnostics:?}") };
    assert_eq!(error.code, "E_ALIAS_CONFLICT");
    assert_eq!(error.details["paths"], serde_json::json!(["data", "data.n"]));
}

#[test]
fn type_mismatch_details_distinguish_expected_and_found() {
    let diagnostics = check("fn f(input: i8) -> u8 { return input; }");
    let errs = errors(&diagnostics);
    let [error] = errs.as_slice() else { panic!("{diagnostics:?}") };
    assert_eq!(error.code, "E_TYPE_MISMATCH");
    assert_eq!(error.details["expected"], "u8");
    assert_eq!(error.details["found"], "i8");
}

#[test]
fn repeat_arrays_check_byte_size_not_just_element_count() {
    let src = "fn f() -> void { let _a = [0u64; 536870912]; }";
    let diagnostics = check(src);
    let errs = errors(&diagnostics);
    let [error] = errs.as_slice() else { panic!("{diagnostics:?}") };
    assert_eq!((error.code, &src[error.span.start..error.span.end]), ("E_TARGET_UNSUPPORTED", "[0u64; 536870912]"));

    let src = "fn f() -> [u64; 536870912] { return [0u64; 536870912]; }";
    let (ast, parsed) = parse_program(src, "test.zorn");
    assert!(parsed.is_empty(), "{parsed:?}");
    let (_, diagnostics) = zorn_ir::lower(ast.unwrap());
    let errs = errors(&diagnostics);
    let [error] = errs.as_slice() else { panic!("{diagnostics:?}") };
    assert_eq!((error.code, &src[error.span.start..error.span.end]), ("E_TARGET_UNSUPPORTED", "[u64; 536870912]"));

    // A return slot avoids the separate 64 KiB local-frame limit.
    accept(&format!("fn f() -> [u64; 536870911] {{ return [0u64; 536870911]; }}{CELL}"));
}

#[test]
fn source_frame_limit_includes_live_parameters_locals_and_temporaries() {
    let diagnostics = |temporary_bytes| check(&format!(r#"
fn take(in temporary: [u8; {temporary_bytes}], a: u8, b: u8) -> u8 {{
    return temporary[0] + a + b;
}}
fn at_limit(left: [u8; 16384], right: [u8; 16384]) -> u8 {{
    let local: [u8; 16384] = [left[0]; 16384];
    return take(in [right[0]; {temporary_bytes}], left[0], local[0]);
}}
"#));

    // All four arrays have byte alignment. Only the borrowed rvalue needs a temporary.
    let accepted = diagnostics(16384);
    assert!(accepted.is_empty(), "{accepted:?}");
    let rejected = diagnostics(16385);
    let errs = errors(&rejected);
    let [error] = errs.as_slice() else { panic!("{rejected:?}") };
    assert_eq!(error.code, "E_FRAME_TOO_LARGE");
    assert_eq!(error.details, serde_json::json!({"function":"at_limit", "size":65537, "limit":65536}));
}

#[test]
fn borrowed_literal_needs_frame_storage_but_a_place_does_not() {
    let diagnostics = check(r#"
fn read(in x: u8) -> u8 { return x; }
fn fits(_pad: [u8; 65535]) -> u8 { return read(in 0u8); }
fn existing(pad: [u8; 65536]) -> u8 { return read(in pad[0]); }
fn exceeds(_pad: [u8; 65536]) -> u8 { return read(in 0u8); }
"#);
    let errs = errors(&diagnostics);
    let [error] = errs.as_slice() else { panic!("{diagnostics:?}") };
    assert_eq!(error.code, "E_FRAME_TOO_LARGE");
    assert_eq!(error.details, serde_json::json!({"function":"exceeds", "size":65537, "limit":65536}));
}

#[test]
fn borrowed_string_charges_its_aligned_descriptor_not_its_contents() {
    for text in ["", "a literal longer than its descriptor"] {
        let diagnostics = check(&format!(r#"
extern "C" fn zorn_log_str(in msg: str) caps [log] -> void;
fn fits(_pad: [u8; 65520]) caps [log] -> void {{ zorn_log_str(in "{text}"); }}
fn exceeds(_pad: [u8; 65521]) caps [log] -> void {{ zorn_log_str(in "{text}"); }}
"#));
        let errs = errors(&diagnostics);
        let [error] = errs.as_slice() else { panic!("{diagnostics:?}") };
        assert_eq!(error.code, "E_FRAME_TOO_LARGE");
        assert_eq!(error.details, serde_json::json!({"function":"exceeds", "size":65544, "limit":65536}));
    }
}

#[test]
fn fix_texts_are_the_expected_edits() {
    let fixed = |snippet: &str| apply(snippet, errors(&check(snippet))[0]);
    assert!(fixed(NEGATIVE[0].0).contains("x + cast<u8>(y)"));
    assert!(fixed(NEGATIVE[1].0).contains("return x;"));
    assert!(fixed(NEGATIVE[10].0).contains("g(in v)"));
    assert!(fixed(NEGATIVE[11].0).contains("g(v)"));
    assert!(fixed(NEGATIVE[12].0).contains("g(inout v)"));
    assert!(fixed(NEGATIVE[21].0).contains("let b = move a;"));
    assert!(fixed(NEGATIVE[26].0).contains("let mut x = 1;"));
    let hoisted = fixed(NEGATIVE[29].0);
    assert!(hoisted.contains("    let bump_result = bump(inout p.x);\n    return add(in p.x, bump_result);"), "{hoisted}");
}

#[test]
fn warnings_name_unused_bindings_and_respect_options() {
    let src = format!("{}{CELL}", "fn f(unused: i64, _quiet: i64) -> void {\n    let local = 1;\n    let _skip = 2;\n}");
    let (_, diagnostics) = check_full(&src);
    let warnings: Vec<_> = diagnostics.iter().filter(|d| d.severity == Severity::Warning).map(at).collect();
    assert_eq!(warnings, ["W_UNUSED_PARAM @ 1:6", "W_UNUSED_VARIABLE @ 2:9"]);
    let mut ir = lower(&src);
    assert!(check_program(&mut ir, Platform::base(), &Options { warnings: false }).is_empty());
}

#[test]
fn five_independent_errors_give_exactly_five_diagnostics() {
    let src = "fn a() -> u8 {\n    return 256;\n}\n\
        fn b() -> i64 {\n    return missing + 1;\n}\n\
        fn c2(x: i64) -> i64 {\n    return x / 0;\n}\n\
        fn d() -> i64 {\n    let x = 1;\n    x = 2;\n    return x;\n}\n\
        fn e(flag: bool) -> i64 {\n    if flag {\n        return 1.5;\n    }\n    return 0;\n}";
    let found: Vec<_> = errors(&check(src)).iter().map(|d| at(d)).collect();
    assert_eq!(found, ["E_LITERAL_RANGE @ 2:12", "E_UNKNOWN_NAME @ 5:12", "E_DIV_ZERO_CONST @ 8:16",
        "E_MUTATE_IN @ 12:5", "E_TYPE_MISMATCH @ 17:16"]);
}

#[test]
fn every_emitted_code_is_registered() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let registered: Vec<_> = zorn_syntax::DIAG_CODES.iter().chain(zorn_ir::DIAG_CODES).chain(zorn_check::DIAG_CODES).map(|c| c.code).collect();
    let mut sorted = registered.clone();
    sorted.sort_unstable();
    sorted.dedup();
    assert_eq!(sorted.len(), registered.len(), "a code is registered twice");
    let mut dirs = vec![dir];
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() { dirs.push(path); continue; }
            let source = std::fs::read_to_string(path).unwrap();
            for piece in source.split('"').skip(1).step_by(2) {
                let code = piece.len() > 2 && (piece.starts_with("E_") || piece.starts_with("W_"))
                    && piece.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_');
                if code { assert!(registered.contains(&piece), "{piece} is emitted but not registered"); }
            }
        }
    }
}

// ----- building blocks for exec/eval units and migrations -------------------------------------

fn state(access: Access) -> Scope<'static> {
    Scope { bindings: vec![Binding { name: "state".into(), ty: "CounterState".into(), access }], ..Scope::default() }
}

#[test]
fn expressions_against_a_checked_program() {
    let ir = accept(COUNTER);
    let expr = parse_expr("state.count + 1", "eval").0.unwrap();
    let unit = check_expr(&ir, &expr, None, &state(Access::ReadOnly));
    assert!(unit.diagnostics.is_empty(), "{:?}", unit.diagnostics);
    assert_eq!(unit.ty.as_deref(), Some("i64"));
    assert_eq!(unit.expression_types, [Some("i64".into()), Some("i64".into()), Some("CounterState".into()), Some("i64".into())]);

    let expr = parse_expr("state.count > 0", "eval").0.unwrap();
    let unit = check_expr(&ir, &expr, Some("bool"), &state(Access::ReadOnly));
    assert!(unit.diagnostics.is_empty());
    let expr = parse_expr("state.count", "eval").0.unwrap();
    let unit = check_expr(&ir, &expr, Some("bool"), &state(Access::ReadOnly));
    assert_eq!(unit.diagnostics.iter().map(|d| d.code).collect::<Vec<_>>(), ["E_TYPE_MISMATCH"]);
    let unit = check_expr(&ir, &expr, None, &Scope::default());
    assert_eq!(unit.diagnostics.iter().map(|d| d.code).collect::<Vec<_>>(), ["E_UNKNOWN_NAME"]);
}

#[test]
fn bodies_with_read_only_and_inout_state() {
    let ir = accept(COUNTER);
    let body = parse_stmts("state.count = state.count + 2;", "exec").0.unwrap();
    let unit = check_body(&ir, "exec", &[], None, &body, &state(Access::InOut));
    assert!(unit.diagnostics.is_empty(), "{:?}", unit.diagnostics);
    let unit = check_body(&ir, "eval", &[], None, &body, &state(Access::ReadOnly));
    assert_eq!(unit.diagnostics.iter().map(|d| d.code).collect::<Vec<_>>(), ["E_MUTATE_IN"]);

    let body = parse_stmts("let a: Arena<u16> = arena_new();\nreturn arena_len(in a);", "exec").0.unwrap();
    let unit = check_body(&ir, "exec", &[], Some("usize"), &body, &Scope::default());
    assert!(unit.diagnostics.is_empty(), "{:?}", unit.diagnostics);
    assert!(unit.new_types.contains_key("Arena<u16>"));
    assert_eq!(unit.drops.jumps.values().next().unwrap(), &["a".to_string()]);
}

#[test]
fn migrate_context_types_old_values_spreads_and_conversions() {
    let old = accept(COUNTER);
    let new = accept(&COUNTER.replace("step_size: i64,", "step_size: i64,\n    label: u8,")
        .replace("step_size: 1 }", "step_size: 1, label: 0 }"));
    fn same(from: &str, to: &str) -> bool { from == to }
    let migrate = |converts: &'static dyn Fn(&str, &str) -> bool| Scope {
        bindings: Vec::new(),
        migrate: Some(MigrateContext { old: &old, binding: "old".into(), from: "CounterState".into(), converts }),
        effects: Effects::Pure(Purity::Migrate),
    };
    let body = parse_stmts("return CounterState { label: 7, count: migrate(in old.count), ..old };", "migrate").0.unwrap();
    let unit = check_body(&new, "migrate", &[], Some("CounterState"), &body, &migrate(&same));
    assert!(unit.diagnostics.is_empty(), "{:?}", unit.diagnostics);

    let without = check_body(&new, "migrate", &[], Some("CounterState"), &body, &Scope::default());
    let codes: Vec<_> = without.diagnostics.iter().map(|d| d.code).collect();
    assert_eq!(codes, ["E_MIGRATE_ONLY_SYNTAX", "E_MIGRATE_ONLY_SYNTAX"]);

    let missing = parse_stmts("return CounterState { count: 1, ..old };", "migrate").0.unwrap();
    let unit = check_body(&new, "migrate", &[], Some("CounterState"), &missing, &migrate(&same));
    assert_eq!(unit.diagnostics.iter().map(|d| d.code).collect::<Vec<_>>(), ["E_MIGRATE_UNDERIVABLE"]);
    assert_eq!(unit.diagnostics[0].details["fields"], serde_json::json!(["label"]));

    let read_only = parse_stmts("old.count = 1;\nreturn CounterState { label: 0, ..old };", "migrate").0.unwrap();
    let unit = check_body(&new, "migrate", &[], Some("CounterState"), &read_only, &migrate(&same));
    assert_eq!(unit.diagnostics.iter().map(|d| d.code).collect::<Vec<_>>(), ["E_MUTATE_IN"]);

    let hash = &old.types["CounterState"].type_hash[..8];
    let typed = parse_stmts(format!("let copy: CounterState#{hash} = old;\nreturn CounterState {{ label: 0, ..copy }};"), "migrate").0.unwrap();
    let unit = check_body(&new, "migrate", &[], Some("CounterState"), &typed, &migrate(&same));
    assert!(unit.diagnostics.is_empty(), "{:?}", unit.diagnostics);
    assert!(unit.expression_types.contains(&Some(format!("CounterState#{}", old.types["CounterState"].type_hash))));
}

#[test]
fn unit_bodies_get_structural_checks() {
    let ir = accept(COUNTER);
    let codes = |src: &str, ret: Option<&str>| {
        let body = parse_stmts(src, "exec").0.unwrap();
        check_body(&ir, "exec", &[], ret, &body, &state(Access::InOut)).diagnostics.iter().map(at).collect::<Vec<_>>()
    };
    assert_eq!(codes("if state.count > 0 {\n    return 1;\n}", Some("i64")), ["E_MISSING_RETURN @ 1:1"]);
    assert!(codes("if state.count > 0 {\n    return 1;\n}\nreturn 0;", Some("i64")).is_empty());
    assert!(codes("state.count = 1;", None).is_empty());
    assert_eq!(codes("while true {\n    break;\n}\ncontinue;", None), ["E_BREAK_OUTSIDE_LOOP @ 4:1"]);
}

const EFFECTS: &str = r#"
extern "C" fn zorn_log_i64(x: i64) caps [log] -> void;
extern "C" fn zorn_clock_now_ns() caps [clock] -> u64;
fn note(x: i64) caps [log] -> void { zorn_log_i64(x); }
fn stamp() caps [clock] -> u64 { return zorn_clock_now_ns(); }
fn twice(x: i64) -> i64 { return x * 2; }
"#;

#[test]
fn unit_effects_are_pure_or_bounded_by_capabilities() {
    let ir = accept(&format!("{COUNTER}{EFFECTS}"));
    let scope = |effects: Effects| Scope { effects, ..state(Access::InOut) };
    let expr = |src: &str, effects: Effects| {
        let e = parse_expr(src, "eval").0.unwrap();
        check_expr(&ir, &e, None, &scope(effects)).diagnostics.iter().map(|d| (d.code, d.details["callee"].clone())).collect::<Vec<_>>()
    };
    let body = |src: &str, effects: Effects| {
        let b = parse_stmts(src, "exec").0.unwrap();
        check_body(&ir, "exec", &[], None, &b, &scope(effects)).diagnostics
    };
    let callee = |name: &str| serde_json::json!(name);

    // Pure units: calls to helpers that declare caps are effects, pure helpers are not.
    assert!(expr("twice(state.count)", Effects::Pure(Purity::Eval)).is_empty());
    assert_eq!(expr("cast<i64>(stamp()) + state.count", Effects::Pure(Purity::Eval)), [("E_IMPURE_EVAL", callee("stamp"))]);
    assert_eq!(expr("stamp() > 0", Effects::Pure(Purity::Invariant)), [("E_IMPURE_INVARIANT", callee("stamp"))]);
    let codes: Vec<_> = body("note(1);\nzorn_log_i64(2);", Effects::Pure(Purity::Migrate)).iter().map(at).collect();
    assert_eq!(codes, ["E_IMPURE_MIGRATE @ 1:1", "E_IMPURE_MIGRATE @ 2:1"]);

    // Bounded units: the cell's ceiling admits some capabilities.
    assert!(body("note(state.count);", Effects::Within(vec!["log".into()])).is_empty());
    let d = body("note(state.count);\nlet _t = stamp();", Effects::Within(vec!["log".into()]));
    assert_eq!(d.iter().map(at).collect::<Vec<_>>(), ["E_CAP_MISSING @ 2:10"]);
    assert_eq!(d[0].details["missing_caps"], serde_json::json!(["clock"]));

    // The default is a unit without capabilities.
    let d = body("note(1);", Effects::default());
    assert_eq!(d.iter().map(at).collect::<Vec<_>>(), ["E_CAP_MISSING @ 1:1"]);
    assert_eq!(d[0].details["missing_caps"], serde_json::json!(["log"]));
}

#[test]
fn hashed_seq_param_reports_migrate_only_syntax_once() {
    let diags = check("struct P { x: i64 }\nfn f(in s: Seq<P#12345678>) -> void {}\n");
    let codes: Vec<_> = errors(&diags).iter().map(|d| d.code).collect();
    assert_eq!(codes, ["E_MIGRATE_ONLY_SYNTAX"], "{diags:?}");
}
