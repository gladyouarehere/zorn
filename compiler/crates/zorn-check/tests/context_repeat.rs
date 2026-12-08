//! `[e; _]` (DESIGN.md §10.3): the count comes only from a concrete expected `[T; N]`, through the
//! ordinary expected-type propagation of full programs, live units and user migrations.

use zorn_check::{Options, PatchOutcome, Platform, check_eval, check_exec, check_program, verify_patch};
use zorn_ir::{ProgramIr, finalize, lower, parse};
use zorn_syntax::{Diagnostic, FileKind, diag::Severity, parse_program};

fn check(source: &str) -> (ProgramIr, Vec<Diagnostic>) {
    let (ast, diagnostics) = parse_program(source, "test.zorn");
    assert!(diagnostics.is_empty(), "parse: {diagnostics:?}\n{source}");
    let (mut ir, diagnostics) = lower(ast.unwrap());
    assert!(diagnostics.is_empty(), "lower: {diagnostics:?}\n{source}");
    let diagnostics = check_program(&mut ir, Platform::base(), &Options::default());
    (ir, diagnostics)
}

fn errors(diagnostics: &[Diagnostic]) -> Vec<(&'static str, String)> {
    diagnostics.iter().filter(|d| d.severity == Severity::Error).map(|d| (d.code, d.message.clone())).collect()
}

fn accept(source: &str) -> ProgramIr {
    let (ir, diagnostics) = check(source);
    assert!(errors(&diagnostics).is_empty(), "{diagnostics:?}\n{source}");
    assert!(ir.expression_types.iter().all(Option::is_some));
    ir
}

/// The type slots of every `[e; _]` and of its child, in source preorder.
fn context_slots(ir: &ProgramIr) -> Vec<(String, String)> {
    let mut slots = Vec::new();
    let mut kinds = Vec::new();
    let FileKind::Program(items) = &ir.ast.kind else { panic!() };
    let mut visit = |e: &zorn_syntax::Expr| kinds.push(matches!(e.kind, zorn_syntax::ExprKind::ContextRepeat(_)));
    for item in items {
        match &item.kind {
            zorn_syntax::ItemKind::Function(f) => zorn_ir::visit_block_exprs(&f.body, &mut visit),
            zorn_syntax::ItemKind::Cell { members, .. } => for member in members {
                if let zorn_syntax::CellMemberKind::Invariant(e) = &member.kind { zorn_ir::visit_exprs(e, &mut visit); }
            },
            _ => {}
        }
    }
    let types: Vec<_> = ir.expression_types.iter().map(|t| t.clone().unwrap()).collect();
    for (i, contextual) in kinds.iter().enumerate() {
        if *contextual { slots.push((types[i].clone(), types[i + 1].clone())); }
    }
    slots
}

const CELL: &str = "
struct Grid { rows: [[u8; 3]; 2], flags: [bool; 4], wide: [i64; 1] }
cell g { state: Grid; caps: []; invariant: state.flags[0usize] == state.flags[1usize]; }
fn g.step(inout s: Grid, _dt: f64) -> void { s.flags = [true; _]; }
";

#[test]
fn every_expected_type_context_supplies_the_extent() {
    let source = format!("{CELL}
fn fill(v: u8) -> [u8; 5] {{ return [v; _]; }}
fn sum(a: [u16; 2]) -> u16 {{ return a[0usize] + a[1usize]; }}
fn g.init() -> Grid {{
    let one: [i32; 1] = [7; _];
    let mut z: [i64; 3] = [0; _];
    z = [-5; _];
    let total = sum([4; _]) + cast<u16>(one[0usize]) + cast<u16>(fill(2u8)[4usize]);
    assert z[2usize] == -5 && total == 13u16;
    return Grid {{ rows: [[1; _]; _], flags: [false; _], wide: [9; _] }};
}}");
    let ir = accept(&source);
    let pairs = |list: &[(&str, &str)]| list.iter().map(|(a, b)| ((*a).to_owned(), (*b).to_owned())).collect::<Vec<_>>();
    assert_eq!(context_slots(&ir), pairs(&[
        ("[bool; 4]", "bool"),                               // assignment to a field
        ("[u8; 5]", "u8"),                                   // return
        ("[i32; 1]", "i32"),                                 // typed binding, N = 1
        ("[i64; 3]", "i64"), ("[i64; 3]", "i64"),            // binding, assignment of a negated literal
        ("[u16; 2]", "u16"),                                 // parameter
        ("[[u8; 3]; 2]", "[u8; 3]"), ("[u8; 3]", "u8"),      // nested: outer and inner extents differ
        ("[bool; 4]", "bool"), ("[i64; 1]", "i64"),          // struct fields
    ]));
    // The explicit spelling of the same layout has the same type hashes and schema.
    let explicit = accept(&source.replace("[[1; _]; _]", "[[1; 3]; 2]"));
    let (c, e) = (finalize(&ir, None).unwrap(), finalize(&explicit, None).unwrap());
    assert_eq!(c.manifest.state_type_hash, e.manifest.state_type_hash);
    assert_eq!(ir.types, explicit.types);
    assert_ne!(c.ir_hash, e.ir_hash);
    assert_ne!(c.fn_body_hashes["g.init"], e.fn_body_hashes["g.init"]);
    assert_eq!(c.fn_body_hashes["fill"], e.fn_body_hashes["fill"]);
    // Fetched IR re-checks to the same slots.
    let mut fetched = parse(&c.ir_json).unwrap();
    assert!(errors(&check_program(&mut fetched, Platform::base(), &Options::default())).is_empty());
    assert_eq!(fetched.expression_types, ir.expression_types);
}

#[test]
fn missing_non_array_and_non_copy_contexts_are_refused() {
    let init = "fn g.init() -> Grid { return Grid { rows: [[1; 3]; 2], flags: [false; 4], wide: [0; 1] }; }";
    for (body, code, needle) in [
        ("let a = [0; _]; assert a[0usize] == 0;", "E_TYPE_ANNOTATION_NEEDED", "[e; _]"),
        // A later use cannot supply a missing type.
        ("let a = [0; _]; let b: [i64; 2] = a; assert b[0usize] == 0;", "E_TYPE_ANNOTATION_NEEDED", "[e; _]"),
        // An explicit outer repeat passes no extent to its element.
        ("let b = [[0u8; _]; 2]; assert b[0usize][0usize] == 0u8;", "E_TYPE_ANNOTATION_NEEDED", "[e; _]"),
        ("let a: i64 = [0; _]; assert a == 0;", "E_TYPE_MISMATCH", "Expected i64, found an array"),
        ("let _a: Option<[u8; 2]> = [0; _];", "E_TYPE_MISMATCH", "found an array"),
        ("let p: Arena<u8> = arena_new(); let a: [Arena<u8>; 2] = [move p; _]; assert arena_len(in a[0usize]) == 0usize;",
            "E_NOT_COPY", "must be Copy, found Arena<u8>"),
        ("let a: [u8; 2] = [true; _]; assert a[0usize] == 0u8;", "E_TYPE_MISMATCH", "Expected u8, found bool"),
        ("let a: [[u8; 2]; 2] = [[0; 3]; _]; assert a[0usize][0usize] == 0u8;", "E_TYPE_MISMATCH", "Expected [u8; 2], found [u8; 3]"),
    ] {
        let source = format!("{CELL}{init}\nfn probe() -> void {{ {body} }}");
        let (_, diagnostics) = check(&source);
        let errors = errors(&diagnostics);
        assert_eq!(errors.len(), 1, "{body}: {errors:?}");
        assert_eq!(errors[0].0, code, "{body}: {errors:?}");
        assert!(errors[0].1.contains(needle), "{body}: {errors:?}");
    }
    // The diagnostic carries the agent-readable expression and the expected type.
    let (_, diagnostics) = check(&format!("{CELL}{init}\nfn probe() -> u8 {{ let a: u8 = [1; _]; return a; }}"));
    let d = diagnostics.iter().find(|d| d.code == "E_TYPE_MISMATCH").unwrap();
    assert_eq!(d.details, serde_json::json!({"expected": "u8", "found": "[_; _]"}));
}

const QUEUE: &str = "
struct Queue { items: [u32; 4], head: usize, len: usize }
cell q { state: Queue; caps: []; invariant: state.len <= state.items.len; }
fn q.init() -> Queue { return Queue { items: [0; _], head: 0usize, len: 0usize }; }
fn q.step(inout s: Queue, _dt: f64) -> void { s.items[s.head] = s.items[s.head] + 1u32; }
fn q.peek(in s: Queue) -> u32 { return s.items[s.head]; }
";

fn live(source: &str) -> (ProgramIr, String) {
    let ir = accept(source);
    let fin = finalize(&ir, None).unwrap();
    (parse(&fin.ir_json).unwrap(), fin.ir_hash)
}

fn verify(live: &ProgramIr, ir_hash: &str, patch: &str) -> PatchOutcome {
    let source = patch.replace("{{ir_hash}}", ir_hash).replace("{{type_hash:Queue}}", &live.types["Queue"].type_hash);
    let (ast, diagnostics) = parse_program(&source, "patch.zorn");
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    let FileKind::Patch(patch) = ast.unwrap().kind else { panic!("expected a patch") };
    let caps = finalize(live, None).unwrap().manifest.caps;
    verify_patch(live, &caps, &[], &patch, Platform::base(), &Options::default())
}

#[test]
fn migration_takes_the_new_field_extent() {
    let (live, hash) = live(QUEUE);
    let patch = "patch q base #{{ir_hash}} {
    struct Queue { items: [u32; 8], head: usize, len: usize }
    migrate Queue#{{type_hash:Queue}} -> Queue (old) {
        let mut next = Queue { items: [0; _], head: 0usize, ..old };
        for i in 0usize..old.len { next.items[i] = old.items[(old.head + i) % old.items.len]; }
        return next;
    }
}";
    let outcome = verify(&live, &hash, patch);
    assert!(errors(&outcome.diagnostics).is_empty(), "{:?}", outcome.diagnostics);
    let [migration] = &outcome.migrations[..] else { panic!("expected one migration") };
    assert!(migration.body.expression_types.iter().any(|t| t == "[u32; 8]"), "{:?}", migration.body.expression_types);
    let merged = outcome.merged.as_ref().unwrap();
    assert_ne!(merged.manifest.state_type_hash, live.types["Queue"].type_hash);
    // The inherited initializer and invariant re-check against the resized declaration.
    let edited = accept(&QUEUE.replace("[u32; 4]", "[u32; 8]"));
    assert_eq!(merged.ir_json, finalize(&edited, None).unwrap().ir_json);
    // Each destination supplies its own extent; without one the migration is refused.
    let local = patch.replace("return next;", "let window: [u32; 4] = [old.items[old.head]; _]; next.items[0usize] = window[3usize]; return next;");
    let outcome = verify(&live, &hash, &local);
    assert!(errors(&outcome.diagnostics).is_empty(), "{:?}", outcome.diagnostics);
    let types = &outcome.migrations[0].body.expression_types;
    assert!(types.iter().any(|t| t == "[u32; 4]") && types.iter().any(|t| t == "[u32; 8]"), "{types:?}");
    let missing = patch.replace("return next;", "let window = [0u32; _]; next.items[0usize] = window[0usize]; return next;");
    let outcome = verify(&live, &hash, &missing);
    let codes: Vec<_> = errors(&outcome.diagnostics).into_iter().map(|e| e.0).collect();
    assert_eq!(codes, ["E_TYPE_ANNOTATION_NEEDED"], "{:?}", outcome.diagnostics);
}

#[test]
fn live_units_use_the_same_contexts() {
    let (live, _) = live(QUEUE);
    let unit = check_exec(&live, "state.items = [state.items[0usize] + 1u32; _];", None).unwrap_or_else(|d| panic!("{d:?}"));
    assert!(unit.expression_types().iter().flatten().any(|t| t == "[u32; 4]"));
    let unit = check_eval(&live, "q.peek(in Queue { items: [7; _], head: 0usize, len: 1usize })").unwrap_or_else(|d| panic!("{d:?}"));
    assert_eq!(unit.result_type(), Some("u32"));
    let diagnostics = check_eval(&live, "[state.head; _]").unwrap_err();
    assert_eq!(diagnostics.iter().map(|d| d.code).collect::<Vec<_>>(), ["E_TYPE_ANNOTATION_NEEDED"]);
}

/// The identities of a program with only explicit repeats. v0.3 computed them with the
/// pre-rename preimages; these are the same identities after the rename (A95), and they must not move.
#[test]
fn explicit_repeat_identities_match_v0_3() {
    let source = "struct Q { items: [u32; 4], rows: [[i8; 2]; 3], head: usize }
cell q { state: Q; caps: []; invariant: state.head < 4usize; }
fn q.init() -> Q { return Q { items: [0; 4], rows: [[-1; 2]; 3], head: 0usize }; }
fn q.step(inout s: Q, _dt: f64) -> void { s.items = [7u32; 4]; }
";
    let fin = finalize(&accept(source), None).unwrap();
    assert_eq!(fin.ir_hash, "55a74bcb0b35e29b18af86cfb0d3c9cdf91e8dfc282173a690955c8bd410f4b4");
    assert_eq!(fin.manifest.state_type_hash, "56f301e517160b661dd3b4e6159db6094d3c12b419204909ad974f1396685880");
}
