//! Fixed-array extents `p.len` (DESIGN.md §10.3, ticket tk-a72367): a read-only computed `usize`
//! of a fixed-array place, accepted in functions, invariants, live units and migrations, and
//! rejected with the existing codes wherever storage would be written, borrowed or moved.
use zorn_check::{Options, PatchOutcome, Platform, check_eval, check_exec, check_program, verify_patch};
use zorn_ir::{ProgramIr, emit, finalize, lower, parse};
use zorn_syntax::{Diagnostic, FileKind, PatchItemKind, diag::Severity, parse_program};
use serde_json::Value;

const CELL: &str = "
struct S { n: i64 }
cell c { state: S; caps: []; }
fn c.init() -> S { return S { n: 0 }; }
fn c.step(inout s: S, dt: f64) -> void { s.n = cast<i64>(dt); }
";

fn check_full(src: &str) -> (ProgramIr, Vec<Diagnostic>) {
    let (program, parsed) = parse_program(src, "test.zorn");
    assert!(parsed.is_empty(), "parse: {parsed:?}\n{src}");
    let (mut ir, lowered) = lower(program.unwrap());
    assert!(lowered.is_empty(), "lower: {lowered:?}\n{src}");
    let diagnostics = check_program(&mut ir, Platform::base(), &Options::default());
    (ir, diagnostics)
}

fn errors(diagnostics: &[Diagnostic]) -> Vec<String> {
    diagnostics.iter().filter(|d| d.severity == Severity::Error)
        .map(|d| format!("{} @ {}:{}", d.code, d.span.line, d.span.col)).collect()
}

/// A complete program that checks, finalizes and round-trips through its canonical IR.
fn accept(src: &str) -> ProgramIr {
    let (ir, diagnostics) = check_full(src);
    assert!(errors(&diagnostics).is_empty(), "{:?}\n{src}", errors(&diagnostics));
    finalize(&ir, None).unwrap_or_else(|e| panic!("finalize: {e}\n{src}"));
    let back = parse(&emit(&ir).unwrap()).unwrap();
    assert_eq!(emit(&back).unwrap(), emit(&ir).unwrap());
    ir
}

fn snippet(src: &str) -> ProgramIr { accept(&format!("{src}{CELL}")) }

/// The error codes and positions of a snippet followed by the minimal cell.
fn reject(src: &str) -> Vec<String> { errors(&check_full(&format!("{src}{CELL}")).1) }

/// The type of every expression whose canonical text is `text`, in function-body preorder.
fn types_of(ir: &ProgramIr, text: &str) -> Vec<String> {
    let FileKind::Program(items) = &ir.ast.kind else { panic!("expected a program") };
    let mut texts = Vec::new();
    for item in items {
        // Expression slots run over the whole program; the snippets put every extent in a function.
        match &item.kind {
            zorn_syntax::ItemKind::Function(f) => zorn_ir::visit_block_exprs(&f.body, |e| texts.push(Some(zorn_syntax::fmt_expr(e)))),
            zorn_syntax::ItemKind::Cell { members, .. } => {
                for m in members {
                    if let zorn_syntax::CellMemberKind::Invariant(e) = &m.kind { zorn_ir::visit_exprs(e, |_| texts.push(None)); }
                }
            }
            _ => {}
        }
    }
    assert_eq!(texts.len(), ir.expression_types.len(), "expression slots");
    texts.iter().zip(&ir.expression_types)
        .filter(|(t, _)| t.as_deref() == Some(text)).map(|(_, ty)| ty.clone().unwrap_or_default()).collect()
}

#[test]
fn extent_of_nested_owned_and_arena_element_places_is_usize() {
    let ir = snippet("
struct Row { cells: [u8; 3] }
struct Holder { rows: [Arena<u32>; 2], grid: [[i64; 3]; 2], pool: Arena<Row> }
fn widths(in h: Holder, i: usize, r: Handle<Row>) -> usize {
    let outer = h.grid.len;
    let inner = h.grid[i].len;
    let owned = h.rows.len;
    let slot = h.pool[r].cells.len;
    return outer + inner + owned + slot;
}
fn owned_rows(in rows: [[Arena<u32>; 2]; 4], i: usize) -> usize {
    return rows.len * rows[i].len;
}
");
    for text in ["h.grid.len", "h.grid[i].len", "h.rows.len", "h.pool[r].cells.len", "rows.len", "rows[i].len"] {
        assert_eq!(types_of(&ir, text), ["usize"], "{text}");
    }
}

#[test]
fn struct_fields_named_len_keep_their_type_and_mutability() {
    let ir = snippet("
struct Queue { len: u32, items: [u64; 4] }
struct Shape { len: [u8; 2] }
fn grow(inout q: Queue, in s: Shape) -> usize {
    q.len = q.len + 1;
    q.len += 1;
    bump(inout q.len);
    return q.items.len + s.len.len;
}
fn bump(inout n: u32) -> void { n += 1; }
");
    assert_eq!(types_of(&ir, "q.len"), ["u32"; 4]);
    assert_eq!(types_of(&ir, "q.items.len"), ["usize"]);
    assert_eq!(types_of(&ir, "s.len"), ["[u8; 2]"]);
    assert_eq!(types_of(&ir, "s.len.len"), ["usize"]);
    // A u32 field named len is not an array: it has no extent.
    assert_eq!(reject("struct Q { len: u32 }\nfn f(in q: Q) -> usize { return q.len.len; }\n"), ["E_UNKNOWN_FIELD @ 2:39"]);
}

#[test]
fn in_borrows_a_scalar_temporary_and_value_uses_need_no_copy() {
    snippet("
struct Box { items: [Arena<u32>; 3] }
fn take(in n: usize) -> usize { return n; }
fn fill(inout items: [Arena<u32>; 3], n: usize) -> void { }
fn uses(inout b: Box) -> usize {
    let a = take(in b.items.len);
    fill(inout b.items, b.items.len);
    fill(inout b.items, take(in b.items.len));
    let mut total = 0usize;
    for i in 0..b.items.len { total += arena_len(in b.items[i]); }
    return a + total;
}
");
}

#[test]
fn writes_inout_and_move_of_an_extent_use_the_existing_codes() {
    let base = "fn bump(inout n: usize) -> void { n += 1; }\n";
    let cases = [
        ("fn f() -> void { let mut a = [0u8; 4]; a.len = 3; }", "E_MUTATE_IN @ 2:40"),
        ("fn f() -> void { let mut a = [0u8; 4]; a.len += 1; }", "E_MUTATE_IN @ 2:40"),
        ("fn f() -> void { let mut a = [0u8; 4]; bump(inout a.len); }", "E_MUTATE_IN @ 2:45"),
        ("fn f() -> usize { let a = [0u8; 4]; return move a.len; }", "E_TYPE_MISMATCH @ 2:44"),
        ("fn f() -> usize { return [1u8, 2u8].len; }", "E_TYPE_MISMATCH @ 2:26"),
        ("fn g() -> [u8; 2] { return [0u8; 2]; }\nfn f() -> usize { return g().len; }", "E_TYPE_MISMATCH @ 3:26"),
        ("fn f() -> u32 { let a = [0u8; 4]; return a.len; }", "E_TYPE_MISMATCH @ 2:42"),
        ("fn f() -> usize { let a = [0u8; 4]; return a.size; }", "E_UNKNOWN_FIELD @ 2:46"),
    ];
    for (src, want) in cases {
        let got = reject(&format!("{base}{src}\n"));
        assert!(got.first().is_some_and(|g| g == want), "{src}: {got:?}");
        // The first error is the extent's own: no unrelated cascade.
        assert_eq!(got.len(), 1, "{src}: {got:?}");
    }
    assert_eq!(
        reject(&format!("{base}fn f() -> void {{ let mut a = [0u8; 4]; let mut b = [0u8; 4]; swap(inout a.len, inout b.len); }}\n")),
        ["E_MUTATE_IN @ 2:67", "E_MUTATE_IN @ 2:80"],
    );
    // The fix of `move p.len` removes the marker.
    let (_, d) = check_full(&format!("fn f() -> usize {{ let a = [0u8; 4]; return move a.len; }}\n{CELL}"));
    let d = d.iter().find(|d| d.code == "E_TYPE_MISMATCH").unwrap();
    assert_eq!(d.fixes.len(), 1);
    assert_eq!(d.fixes[0].replacement, "");
}

#[test]
fn constant_index_and_use_after_move_rejections_are_kept() {
    assert_eq!(reject("fn f(in m: [[u8; 2]; 3]) -> usize { return m[3].len; }\n"), ["E_INDEX_OOB_CONST @ 1:46"]);
    assert_eq!(
        reject("fn f() -> usize { let a: [Arena<u32>; 2] = [arena_new(), arena_new()]; let b = move a; return a.len; }\n"),
        ["E_USE_AFTER_MOVE @ 1:95"],
    );
    // A move in a later operand of the same expression still counts (§4.7, §5.2).
    assert_eq!(
        reject("fn k(move a: [Arena<u32>; 2]) -> usize { return 0; }\nfn f() -> usize { let a: [Arena<u32>; 2] = [arena_new(), arena_new()]; return k(move a) + a.len; }\n"),
        ["E_USE_AFTER_MOVE @ 2:91"],
    );
}

const QUEUE: &str = "
struct Queue { items: [u64; 4], head: usize, len: usize }
cell q { state: Queue; caps: []; invariant: state.head < state.items.len; invariant: state.len <= state.items.len; }
fn q.init() -> Queue { return Queue { items: [0u64; 4], head: 0, len: 0 }; }
fn q.step(inout s: Queue, dt: f64) -> void {
    if s.len < s.items.len {
        s.items[(s.head + s.len) % s.items.len] = cast<u64>(s.len);
        s.len += 1;
    }
}
";

#[test]
fn invariants_and_live_units_read_the_extent() {
    let live = parse(&finalize(&accept(QUEUE), None).unwrap().ir_json).unwrap();
    let eval = check_eval(&live, "state.items.len - state.len").unwrap();
    assert_eq!(eval.diagnostics().iter().filter(|d| d.severity == Severity::Error).count(), 0);
    check_exec(&live, "state.items[state.items.len - 1] = 9u64;\nstate.head = state.items.len - 1;", None).unwrap();
    let e = check_exec(&live, "state.items.len = 8;", None).unwrap_err();
    assert_eq!(e.iter().map(|d| d.code).collect::<Vec<_>>(), ["E_MUTATE_IN"]);
    let e = check_eval(&live, "[state.head, 0usize].len").unwrap_err();
    assert_eq!(e.iter().map(|d| d.code).collect::<Vec<_>>(), ["E_TYPE_MISMATCH"]);
}

fn verify(live: &ProgramIr, hash: &str, patch: &str) -> PatchOutcome {
    let patch = patch.replace("{{ir_hash}}", hash).replace("{{type_hash:Queue}}", &live.types["Queue"].type_hash);
    let (ast, d) = parse_program(&patch, "patch.zorn");
    assert!(d.is_empty(), "{d:?}");
    let FileKind::Patch(p) = ast.unwrap().kind else { panic!("expected a patch") };
    verify_patch(live, &[], &[], &p, Platform::base(), &Options::default())
}

const GROW: &str = "
patch q base #{{ir_hash}} {
    struct Queue { items: [u64; 8], head: usize, len: usize }
    migrate Queue#{{type_hash:Queue}} -> Queue (old) {
        let mut next = Queue { items: [0u64; 8], head: 0usize, ..old };
        for i in 0..old.len {
            next.items[i] = old.items[(old.head + i) % old.items.len];
        }
        assert next.items.len > old.items.len;
        return next;
    }
    fn q.init() -> Queue { return Queue { items: [0u64; 8], head: 0, len: 0 }; }
}
";

#[test]
fn a_migration_reads_the_old_extent_and_cannot_write_it() {
    let fin = finalize(&accept(QUEUE), None).unwrap();
    let live = parse(&fin.ir_json).unwrap();
    let outcome = verify(&live, &fin.ir_hash, GROW);
    assert!(errors(&outcome.diagnostics).is_empty(), "{:?}", errors(&outcome.diagnostics));
    let checked = &outcome.migrations[0].body;
    let PatchItemKind::Migrate { body, .. } = &checked.decl.kind else { panic!("expected a migrate body") };
    let mut texts = Vec::new();
    zorn_ir::visit_block_exprs(body, |e| texts.push(zorn_syntax::fmt_expr(e)));
    let types = &checked.expression_types;
    let of = |t: &str| texts.iter().zip(types).filter(|(x, _)| x.as_str() == t).map(|(_, ty)| ty.clone()).collect::<Vec<_>>();
    assert_eq!(of("old.items"), ["[u64; 4]"; 3], "the old extent reads the old type");
    assert_eq!(of("next.items"), ["[u64; 8]"; 2]);
    assert_eq!(of("old.items.len"), ["usize"; 2]);
    assert_eq!(of("next.items.len"), ["usize"]);

    let write = GROW.replace("assert next.items.len > old.items.len;", "old.items.len = 8;");
    let outcome = verify(&live, &fin.ir_hash, &write);
    assert_eq!(outcome.diagnostics.iter().filter(|d| d.severity == Severity::Error).map(|d| d.code).collect::<Vec<_>>(), ["E_MUTATE_IN"]);
}

#[test]
fn borrowing_an_extent_in_a_migration_requires_a_live_source() {
    let fin = finalize(&accept(QUEUE), None).unwrap();
    let live = parse(&fin.ir_json).unwrap();
    let patch = GROW.replace("return next;", "
        let scratch: [Arena<u32>; 2] = [arena_new(), arena_new()];
        let _owned = move scratch;
        let width: usize = migrate(in scratch.len);
        assert width == 2;
        return next;");
    let outcome = verify(&live, &fin.ir_hash, &patch);
    let errors: Vec<_> = outcome.diagnostics.iter().filter(|d| d.severity == Severity::Error).collect();
    assert_eq!(errors.iter().map(|d| d.code).collect::<Vec<_>>(), ["E_USE_AFTER_MOVE"], "{errors:?}");
    let span = &errors[0].span;
    assert_eq!(&patch.replace("{{ir_hash}}", &fin.ir_hash)
        .replace("{{type_hash:Queue}}", &live.types["Queue"].type_hash)[span.start..span.end], "scratch");
}

#[test]
fn extent_is_an_ordinary_typed_field_node() {
    let ir = snippet("fn f(in a: [i32; 5]) -> usize { return a.len; }\n");
    let wire: Value = serde_json::from_slice(&emit(&ir).unwrap()).unwrap();
    let mut found = Vec::new();
    fn walk(v: &Value, found: &mut Vec<Value>) {
        match v {
            Value::Object(m) => {
                if m.get("expr").and_then(Value::as_str) == Some("field") && m["value"][1] == "len" { found.push(v.clone()); }
                m.values().for_each(|x| walk(x, found));
            }
            Value::Array(a) => a.iter().for_each(|x| walk(x, found)),
            _ => {}
        }
    }
    walk(&wire, &mut found);
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0]["type"], "usize");
    assert_eq!(found[0]["value"][1], "len");
    assert_eq!(found[0]["value"][0]["kind"]["type"], "[i32; 5]");

    // A recorded type that disagrees with the checked extent does not keep the program identity.
    let bytes = emit(&ir).unwrap();
    let text = String::from_utf8(bytes.clone()).unwrap();
    let forged = text.replacen(r#""expr":"field","type":"usize""#, r#""expr":"field","type":"u64""#, 1);
    assert_ne!(forged, text, "forging needs the encoded field node");
    if let Ok(mut imported) = parse(forged.as_bytes()) {
        let d = check_program(&mut imported, Platform::base(), &Options::default());
        assert!(errors(&d).is_empty(), "{:?}", errors(&d));
        assert_eq!(emit(&imported).unwrap(), bytes, "re-checking restores the checked type");
        assert_ne!(finalize(&imported, None).unwrap().ir_json, forged.into_bytes());
    }
}

