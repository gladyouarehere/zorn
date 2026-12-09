//! Counted loops over sequences (ticket tk-55ee78): a pure body reads each `name.field` sequence
//! header once per chunk, and a body of affine element accesses runs a chunk without per-element
//! checks once a guard has proved all of them. In a function the proved copy runs in a helper
//! with `restrict` element storage, after the guard has also proved that the storage it writes
//! overlaps no other sequence's storage. Each program is built twice, as is and with an
//! always-true `assert` that keeps the same loop on the checked path. Both must report the same
//! status, trap, trap site and complete state: results, empty and short tails, a bound failure
//! in the middle of a chunk, an overflowing invariant index, a deadline delivered at a poll,
//! recurrences through one sequence, and read-only borrows that share storage.

mod common;

use common::*;
use serde_json::Value;

/// `{BODY}` is the inner loop body, `{N}` the trip count, `{X}`/`{Y}` sequence lengths, `{OFF}` an
/// index offset and `{K}` an invariant factor.
const TEMPLATE: &str = r#"
struct State { x: Seq<f64>, y: Seq<f64>, acc: f64, n: usize }
cell c { state: State; caps: []; }
fn fill(inout v: Seq<f64>, len: usize, scale: f64) -> void {
    for i in 0usize..len { seq_push(inout v, cast<f64>(i) * scale + 1.0); }
}
fn c.init() -> State {
    let mut s = State { x: seq_new(), y: seq_new(), acc: 0.0, n: {N} };
    fill(inout s.x, {X}, 0.5);
    fill(inout s.y, {Y}, 0.25);
    return move s;
}
fn c.step(inout s: State, dt: f64) -> void {
    let n = s.n;
    let off = {OFF};
    let k = {K};
    let a = 1.5;
    let mut acc = 0.0;
    for j in 0usize..n {
        {BODY}
    }
    s.acc = acc;
}
"#;

const AXPY: &str = "s.y[off + j] += a * s.x[j];";
const SCALED: &str = "s.y[k * off + j] = s.x[j] - a;";
const DOT: &str = "let t = s.x[j]; acc += t * s.y[j + off];";
const COPY: &str = "s.y[j] = s.x[j];";

fn source(body: &str, n: &str, x: usize, y: usize, off: &str, k: &str, checked: bool) -> String {
    let body = if checked { format!("assert j < n; {body}") } else { body.into() };
    TEMPLATE.replace("{BODY}", &body).replace("{N}", n).replace("{X}", &format!("{x}usize"))
        .replace("{Y}", &format!("{y}usize")).replace("{OFF}", off).replace("{K}", k)
}

fn run(source: &str, cc: &str, args: &[&str], tag: &str) -> (Value, String) {
    let ir = program(source);
    let dir = TempDir::new(tag);
    let built = build(&ir, dir.path(), cc, "-O2", &[]).unwrap_or_else(|e| panic!("{cc}: {e}: {}", e.details));
    let mut args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
    args.extend(["--ticks".into(), "1".into()]);
    let run = run_cell(&built.binary, false, &args);
    assert!(run.json.is_object(), "{cc}: {}", run.stderr);
    (run.json, built.generated.c_source)
}

/// Runs the fast and the checked build of one case and returns the fast report.
fn same(case: &str, body: &str, n: &str, x: usize, y: usize, off: &str, k: &str, args: &[&str]) -> Vec<Value> {
    same_src(case, &source(body, n, x, y, off, k, false), &source(body, n, x, y, off, k, true), args)
}

/// `same` for two whole programs: one with a proved chunk and its checked twin.
fn same_src(case: &str, fast_src: &str, checked_src: &str, args: &[&str]) -> Vec<Value> {
    let mut reports = Vec::new();
    for cc in compilers() {
        let (fast, c) = run(fast_src, cc, args, "proved-chunk");
        assert!(c.contains("/* zorn_proved_chunk */"), "{case}: no proved chunk\n{c}");
        // A function runs the proved copy in a helper with `restrict` element storage.
        assert!(c.contains("*restrict "), "{case}: no restrict helper\n{c}");
        let (checked, c) = run(checked_src, cc, args, "proved-chunk-checked");
        assert!(!c.contains("/* zorn_proved_chunk */"), "{case}: the assert must keep the checked loop");
        for key in ["status", "trap", "state", "state_valid"] {
            assert_eq!(comparable(&fast[key]), comparable(&checked[key]),
                "{case} ({cc}): {key} differs\nfast {fast}\nchecked {checked}");
        }
        reports.push(fast);
    }
    reports
}

/// The assert of the checked build is a line and a trap site of its own; everything else of a
/// trap (code, expression, column, function, phase) must agree.
fn comparable(v: &Value) -> Value {
    let mut v = v.clone();
    if let Some(trap) = v.as_object_mut() { trap.remove("line"); trap.remove("site"); }
    v
}

fn f64s(v: &Value) -> Vec<f64> { v.as_array().unwrap().iter().map(|x| x.as_f64().unwrap()).collect() }
fn init(len: usize, scale: f64) -> Vec<f64> { (0..len).map(|i| i as f64 * scale + 1.0).collect() }

#[test]
fn results_and_tails_match_the_checked_loop_and_the_model() {
    // Empty, one-element, short and multi-chunk loops with a partial last chunk.
    for n in [0usize, 1, 3, 4096, 4097, 9000] {
        let len = n + 3;
        for report in same("axpy", AXPY, &format!("{n}usize"), len, len, "3usize", "1usize", &[]) {
            assert!(report["trap"].is_null(), "{report}");
            let (x, mut y) = (init(len, 0.5), init(len, 0.25));
            for j in 0..n { y[3 + j] += 1.5 * x[j]; }
            assert_eq!(f64s(&report["state"]["y"]), y, "n = {n}");
        }
        for report in same("dot", DOT, &format!("{n}usize"), len, len, "2usize", "1usize", &[]) {
            let (x, y) = (init(len, 0.5), init(len, 0.25));
            let mut acc = 0.0;
            for j in 0..n { let t = x[j]; acc += t * y[j + 2]; }
            assert_eq!(report["state"]["acc"].as_f64().unwrap(), acc, "n = {n}");
        }
    }
    // An invariant product in the index.
    for report in same("scaled", SCALED, "100usize", 100, 160, "20usize", "3usize", &[]) {
        let (x, mut y) = (init(100, 0.5), init(160, 0.25));
        for j in 0..100 { y[60 + j] = x[j] - 1.5; }
        assert_eq!(f64s(&report["state"]["y"]), y);
    }
}

#[test]
fn a_failing_bound_traps_at_the_first_failing_element_after_the_earlier_stores() {
    // y is one element short: the last iteration of the second chunk fails, after 4999 stores.
    for report in same("axpy short", AXPY, "5000usize", 5000, 5002, "3usize", "1usize", &[]) {
        assert_eq!(report["trap"]["code"], "TRAP_INDEX_OOB", "{report}");
        assert_eq!(report["trap"]["what"], "s.y[off + j]");
        let (x, mut y) = (init(5000, 0.5), init(5002, 0.25));
        for j in 0..4999 { y[3 + j] += 1.5 * x[j]; }
        assert_eq!(f64s(&report["state"]["y"]), y);
    }
    // The read side fails first in the source order: x is shorter than the trip count.
    for report in same("copy short", COPY, "10usize", 7, 10, "0usize", "1usize", &[]) {
        assert_eq!(report["trap"]["code"], "TRAP_INDEX_OOB", "{report}");
        assert_eq!(report["trap"]["what"], "s.x[j]");
        let mut y = init(10, 0.25);
        y[..7].copy_from_slice(&init(7, 0.5));
        assert_eq!(f64s(&report["state"]["y"]), y);
    }
    // A short constant loop (no strip mining) and an index past the end of the address space.
    for (n, off, what) in [("5usize", "2usize", "s.y[off + j]"), ("3usize", "18446744073709551614usize", "s.y[off + j]")] {
        for report in same("short", AXPY, n, 8, 6, off, "1usize", &[]) {
            assert_eq!(report["trap"]["code"], "TRAP_INDEX_OOB", "{report}");
            assert_eq!(report["trap"]["what"], what);
        }
    }
}

#[test]
fn an_overflowing_invariant_index_traps_before_any_store() {
    for report in same("overflow", SCALED, "4usize", 4, 4, "9223372036854775808usize", "2usize", &[]) {
        assert_eq!(report["trap"]["code"], "TRAP_INT_OVERFLOW", "{report}");
        assert_eq!(report["trap"]["what"], "k * off");
        assert_eq!(f64s(&report["state"]["y"]), init(4, 0.25));
    }
}

#[test]
fn a_deadline_stops_the_loop_at_the_same_poll() {
    for polls in ["1", "2", "3"] {
        for report in same("deadline", AXPY, "20000usize", 20003, 20003, "3usize", "1usize",
            &["--deadline-safepoints", polls]) {
            assert_eq!(report["trap"]["code"], "TRAP_DEADLINE", "{report}");
        }
    }
}

#[test]
fn bodies_that_can_change_a_header_or_trap_otherwise_keep_the_checked_loop() {
    // Headers are snapshotted only for a proved chunk (alone they slowed physics `jacobi`).
    let shapes = [
        // A push can move the elements.
        ("s.y[j] = 1.0; seq_push(inout s.y, 2.0);", false),
        ("fill(inout s.y, 1usize, 1.0); s.y[j] = 1.0;", false),
        // Checked work that the guard does not cover.
        ("s.y[j] = s.x[j * 2usize];", false),
        ("s.y[off - j] = s.x[j];", false),
        ("s.y[j + j] = s.x[j];", false),
        ("s.y[j] = cast<f64>(j);", false),
        ("s.y[j] = s.x[j] / cast<f64>(n);", false),
        ("let q = n / 2usize; s.y[j] = s.x[q];", false),
        ("s.y[off + j] = s.x[j]; acc += 1.0; if acc > 2.0 { break; }", false),
        ("s.y[j] = s.x[j]; assert j < n;", false),
        // Monotone affine trees, affine lets and conditions that cannot trap.
        ("s.y[off + j] = s.x[j];", true),
        ("let p = k * off + j; s.y[p - 1usize] = s.x[p - off];", true),
        ("if n % 2usize == 0usize { s.y[j] = s.x[j]; } else { s.y[j + 1usize] = 0.5 * s.x[j]; }", true),
        ("let t = s.x[j]; if t > 1.0 { acc += t; }", true),
    ];
    for (body, proved) in shapes {
        let src = source(body, "4usize", 8, 8, "1usize", "1usize", false);
        let dir = TempDir::new("proved-chunk-shape");
        let built = build(&program(&src), dir.path(), compilers()[0], "-O2", &[])
            .unwrap_or_else(|e| panic!("{body}: {e}: {}", e.details));
        let c = &built.generated.c_source;
        let step = &c[c.find("/* fn c.step").expect("step")..];
        assert_eq!(step.contains("const zorn_seq_t "), proved, "{body}\n{step}");
        assert_eq!(step.contains("/* zorn_proved_chunk */"), proved, "{body}\n{step}");
    }
    // A local written in the body cannot be the invariant part of an index.
    let mut written = source("off += 0usize; s.y[off + j] = s.x[j];", "4usize", 8, 8, "1usize", "1usize", false);
    written = written.replace("let off = 1usize;", "let mut off = 1usize;");
    let dir = TempDir::new("proved-chunk-shape");
    let built = build(&program(&written), dir.path(), compilers()[0], "-O2", &[]).unwrap();
    assert!(!built.generated.c_source.contains("/* zorn_proved_chunk */"));
}

const STENCIL: &str = "let p = k * off + j; if n % 2usize == 0usize { s.y[p] = 0.25 * (s.x[p - off] + s.x[p + off] + s.x[p - 1usize] + s.x[p + 1usize]); } else { s.y[p] = s.x[p]; }";

#[test]
fn branches_with_different_lets_of_one_name_are_each_guarded() {
    // In the else branch `p` overruns y; the same index text `s.y[p]` must not share a guard.
    let body = "if n % 2usize == 0usize { let p = j; s.y[p] = 1.0; } else { let p = j + off; s.y[p] = 2.0; }";
    for report in same("branch lets", body, "5usize", 8, 8, "4usize", "1usize", &[]) {
        assert_eq!(report["trap"]["code"], "TRAP_INDEX_OOB", "{report}");
        assert_eq!(report["trap"]["what"], "s.y[p]");
        let mut y = init(8, 0.25);
        for v in &mut y[4..8] { *v = 2.0; }
        assert_eq!(f64s(&report["state"]["y"]), y);
    }
}

#[test]
fn stencils_with_affine_lets_subtractions_and_branches_match_the_checked_loop() {
    // p - 1 underflows at the first iteration when k * off + 0 == 0; p + off overruns at the last.
    let model = |n: usize, x: usize, y: usize, off: usize, k: usize| -> Result<Vec<f64>, usize> {
        let (xs, mut ys) = (init(x, 0.5), init(y, 0.25));
        for j in 0..n {
            let p = k * off + j;
            let reads = [p.checked_sub(off), Some(p + off), p.checked_sub(1), Some(p + 1)];
            if reads.iter().any(|r| r.is_none_or(|r| r >= x)) || p >= y { return Err(j); }
            ys[p] = 0.25 * (xs[p - off] + xs[p + off] + xs[p - 1] + xs[p + 1]);
        }
        Ok(ys)
    };
    for (n, x, y, off, k) in [(0usize, 8, 8, 2usize, 1usize), (6, 16, 16, 4, 2), (5000, 5040, 5040, 16, 1), (4, 16, 16, 1, 0), (6, 13, 16, 4, 1)] {
        let reports = same("stencil", STENCIL, &format!("{n}usize"), x, y, &format!("{off}usize"), &format!("{k}usize"), &[]);
        for report in reports {
            match model(n, x, y, off, k) {
                Ok(ys) => assert_eq!(f64s(&report["state"]["y"]), ys, "{n} {x} {y} {off} {k}: {report}"),
                Err(_) => assert!(report["trap"]["code"] == "TRAP_INDEX_OOB" || report["trap"]["code"] == "TRAP_INT_OVERFLOW",
                    "{n} {x} {y} {off} {k}: {report}"),
            }
        }
    }
}

/// Two read-only borrows of one sequence and a disjoint written one (`{ASSERT}` keeps the
/// checked loop).
const BORROWS: &str = r#"
struct State { x: Seq<f64>, y: Seq<f64>, acc: f64, n: usize }
cell c { state: State; caps: []; }
fn fill(inout v: Seq<f64>, len: usize, scale: f64) -> void {
    for i in 0usize..len { seq_push(inout v, cast<f64>(i) * scale + 1.0); }
}
fn c.init() -> State {
    let mut s = State { x: seq_new(), y: seq_new(), acc: 0.0, n: 5000usize };
    fill(inout s.x, 5001usize, 0.5);
    fill(inout s.y, 5000usize, 0.25);
    return move s;
}
fn mix(inout out: Seq<f64>, in a: Seq<f64>, in b: Seq<f64>, n: usize) -> void {
    for j in 0usize..n { {ASSERT}out[j] = a[j] + b[j + 1usize]; }
}
fn c.step(inout s: State, dt: f64) -> void {
    mix(inout s.y, in s.x, in s.x, s.n);
}
"#;

/// Fields of a borrowed aggregate and of the state read in the body, a local accumulated.
const FIELDS: &str = r#"
struct P { scale: f64, shift: f64 }
struct State { x: Seq<f64>, y: Seq<f64>, acc: f64, n: usize }
cell c { state: State; caps: []; }
fn fill(inout v: Seq<f64>, len: usize, scale: f64) -> void {
    for i in 0usize..len { seq_push(inout v, cast<f64>(i) * scale + 1.0); }
}
fn c.init() -> State {
    let mut s = State { x: seq_new(), y: seq_new(), acc: 0.5, n: 5000usize };
    fill(inout s.x, 5000usize, 0.5);
    fill(inout s.y, 5000usize, 0.25);
    return move s;
}
fn scale(inout s: State, in p: P) -> void {
    let n = s.n;
    let mut acc = 0.0;
    for j in 0usize..n { {ASSERT}s.y[j] = s.x[j] * p.scale + p.shift + s.acc; acc += s.y[j]; }
    s.acc = acc;
}
fn c.step(inout s: State, dt: f64) -> void {
    let p = P { scale: 1.5, shift: 0.25 };
    scale(inout s, in p);
}
"#;

fn twin(src: &str, checked: bool) -> String { src.replace("{ASSERT}", if checked { "assert j < n; " } else { "" }) }

/// The helper of the proved chunk in function `name` and the text of that function.
fn helper_and_fn(src: &str, name: &str) -> (String, String) {
    let dir = TempDir::new("proved-chunk-helper");
    let built = build(&program(src), dir.path(), compilers()[0], "-O2", &[])
        .unwrap_or_else(|e| panic!("{e}: {}", e.details));
    let c = &built.generated.c_source;
    let start = c.find(&format!("/* fn {name}(")).expect("function");
    let end = start + c[start..].find("\n}\n").expect("end of function");
    let helper = c[..start].rfind("static inline __attribute__((always_inline)) void zorn_g_chunk").expect("helper");
    (c[helper..start].to_string(), c[start..end].to_string())
}

#[test]
fn proved_chunks_run_in_restrict_helpers_once_written_storage_is_proved_disjoint() {
    let one = |body| source(body, "4usize", 8, 8, "1usize", "1usize", false);
    // (program, function, restrict pointers, const ones, storage ranges, overlap tests)
    let cases = [
        (one(AXPY), "c.step", 2, 1, 2, 1),
        // Only reads: no overlap matters.
        (one(DOT), "c.step", 2, 2, 0, 0),
        // One sequence read and written through one pointer.
        (one("s.y[j + 1usize] = s.y[j] * 0.5;"), "c.step", 1, 0, 0, 0),
        // The written storage against each read one; the two read borrows may share storage.
        (twin(BORROWS, false), "mix", 3, 2, 3, 2),
        (twin(FIELDS, false), "scale", 2, 1, 2, 1),
    ];
    for (src, name, ptrs, consts, ranges, tests) in cases {
        let (helper, f) = helper_and_fn(&src, name);
        let sig = &helper[..helper.find('\n').unwrap()];
        assert_eq!(sig.matches("*restrict ").count(), ptrs, "{name}: {sig}");
        assert_eq!(sig.matches("const double *restrict ").count(), consts, "{name}: {sig}");
        assert_eq!(f.matches("(uintptr_t)").count(), ranges, "{name}\n{f}");
        assert_eq!(f.matches(" || ").count(), tests, "{name}\n{f}");
        assert_eq!(f.matches("zorn_g_chunk").count(), 1, "{name}\n{f}");
    }
    // A local the body assigns is passed by address, an aggregate by const address.
    let (_, f) = helper_and_fn(&one(DOT), "c.step");
    assert!(f.contains("&(v_acc)"), "{f}");
    let (helper, f) = helper_and_fn(&twin(FIELDS, false), "scale");
    assert!(f.contains("&(v_acc)") && f.contains("&((*v_p))") && f.contains("&((*v_s))"), "{f}");
    assert_eq!(helper.matches("const zorn_t_").count(), 2, "{helper}");
}

#[test]
fn recurrences_through_one_sequence_match_the_checked_loop() {
    // Each element depends on the previous (forward) or the next (backward) one, across chunks.
    // Sums of quarters stay short decimals, which the JSON report carries exactly.
    let n = 9000;
    let fwd = same("forward", "s.y[j + 1usize] = s.y[j] + s.x[j];", &format!("{n}usize"), n, n + 1, "0usize", "1usize", &[]);
    for report in fwd {
        let (x, mut y) = (init(n, 0.5), init(n + 1, 0.25));
        for j in 0..n { y[j + 1] = y[j] + x[j]; }
        assert_eq!(f64s(&report["state"]["y"]), y);
    }
    let bwd = same("backward", "s.y[j] = s.y[j + 1usize] + s.x[j];", &format!("{n}usize"), n, n + 1, "0usize", "1usize", &[]);
    for report in bwd {
        let (x, mut y) = (init(n, 0.5), init(n + 1, 0.25));
        for j in 0..n { y[j] = y[j + 1] + x[j]; }
        assert_eq!(f64s(&report["state"]["y"]), y);
    }
}

#[test]
fn borrowed_sequences_and_fields_match_the_checked_loop() {
    let x = init(5001, 0.5);
    for report in same_src("borrows", &twin(BORROWS, false), &twin(BORROWS, true), &[]) {
        assert!(report["trap"].is_null(), "{report}");
        let y: Vec<f64> = (0..5000).map(|j| x[j] + x[j + 1]).collect();
        assert_eq!(f64s(&report["state"]["y"]), y);
    }
    for report in same_src("fields", &twin(FIELDS, false), &twin(FIELDS, true), &[]) {
        assert!(report["trap"].is_null(), "{report}");
        let y: Vec<f64> = (0..5000).map(|j| x[j] * 1.5 + 0.25 + 0.5).collect();
        let acc = y.iter().fold(0.0, |acc, v| acc + v);
        assert_eq!(f64s(&report["state"]["y"]), y);
        assert_eq!(report["state"]["acc"].as_f64().unwrap(), acc);
    }
}

#[test]
fn proved_chunks_are_clean_under_sanitizers() {
    let cc = compilers()[0];
    let mut cases = Vec::new();
    for (body, n, y, trap) in [(AXPY, "4097usize", 4100, false), (AXPY, "5000usize", 5002, true), (SCALED, "100usize", 160, false)] {
        cases.push((source(body, n, 5000, y, if body == SCALED { "20usize" } else { "3usize" }, "3usize", false), trap));
    }
    cases.extend([(twin(BORROWS, false), false), (twin(FIELDS, false), false)]);
    for (src, trap) in cases {
        let dir = TempDir::new("proved-chunk-asan");
        let built = build(&program(&src), dir.path(), cc, "-O1", SANITIZE).unwrap_or_else(|e| panic!("{e}: {}", e.details));
        assert!(built.generated.c_source.contains("/* zorn_proved_chunk */"));
        let run = run_cell(&built.binary, true, &["--ticks".into(), "1".into()]);
        assert!(run.code == Some(0) || trap, "exit {:?}\n{}\n{src}", run.code, run.stderr);
        assert_eq!(run.json["trap"].is_null(), !trap, "{}\n{}\n{src}", run.json, run.stderr);
        assert!(!run.stderr.contains("Sanitizer"), "{}", run.stderr);
    }
}

fn nested(rows: usize, cols: usize, len: usize, stride: &str, checked: bool) -> String {
    let update = "let p = r * k + j; if r % 2usize == 0usize { s.y[p] -= row * s.x[j]; } else { s.y[p] += row * s.x[j]; }";
    source(update, &format!("{cols}usize"), cols.max(rows), len, "0usize", stride, checked)
        .replace("for j in 0usize..n", &format!(
            "for r in 1usize..{}usize {{ let row = s.x[r - 1usize]; for j in 0usize..n", rows + 1))
        .replace("s.acc = acc;", "} s.acc = acc;")
}

#[test]
fn nested_proof_preserves_tails_first_failure_and_poll_state() {
    for (rows, cols, len, stride, trap) in [
        (0, 3, 0, "3usize", None), (2, 0, 0, "0usize", None),
        (3, 4, 16, "4usize", None), (2, 4097, 12291, "4097usize", None),
        (3, 4, 14, "4usize", Some("TRAP_INDEX_OOB")),
        (2, 4, 8, "18446744073709551615usize", Some("TRAP_INDEX_OOB")),
    ] {
        let fast = nested(rows, cols, len, stride, false);
        let checked = nested(rows, cols, len, stride, true);
        for cc in compilers() {
            let (got, c) = run(&fast, cc, &[], "nest");
            let (want, _) = run(&checked, cc, &[], "checked-nest");
            assert!(c.contains("goto zorn_g_nest_done"), "{cc}: no nest proof");
            assert_eq!(got["trap"]["code"].as_str(), trap);
            assert_eq!(comparable(&got["trap"]), comparable(&want["trap"]));
            assert_eq!(got["state"], want["state"]);
        }
    }
    for checked in [false, true] {
        let src = nested(2, 3, 9, "18446744073709551615usize", checked)
            .replace("r * k + j", "(r + 1usize) * k + j");
        for cc in compilers() {
            let (report, _) = run(&src, cc, &[], "nest-overflow");
            assert_eq!(report["trap"]["code"], "TRAP_INT_OVERFLOW");
            assert_eq!(f64s(&report["state"]["y"]), init(9, 0.25));
        }
    }
    for cc in compilers() {
        let src = nested(3, 4, 16, "4usize", false);
        let dir = TempDir::new("nest-sanitizers");
        let mut flags = SANITIZE.to_vec();
        // Keep Clang's ASan instrumentation without exporting its section-boundary symbols.
        if cc == "clang" { flags.push("-fno-sanitize-address-globals-dead-stripping"); }
        let built = build(&program(&src), dir.path(), cc, "-O1", &flags).unwrap();
        let r = run_cell(&built.binary, true, &["--ticks".into(), "1".into()]);
        assert_eq!(r.code, Some(0), "{}", r.stderr);
        assert!(!r.stderr.contains("Sanitizer"), "{}", r.stderr);
        for polls in ["1", "2", "3", "4", "5"] {
            let args = ["--deadline-safepoints", polls];
            let (got, _) = run(&src, cc, &args, "nest-deadline");
            let (want, _) = run(&nested(3, 4, 16, "4usize", true), cc, &args, "checked-deadline");
            assert_eq!(got["trap"]["code"], "TRAP_DEADLINE");
            assert_eq!(comparable(&got["trap"]), comparable(&want["trap"]));
            assert_eq!(got["state"], want["state"]);
        }
    }
}

#[test]
fn two_output_streams_preserve_strided_bounds_and_partial_stores() {
    let body = "let p = k * off + j; s.x[j] += s.y[p]; s.y[p + off] = s.x[j];";
    for (len, trap) in [(15, None), (13, Some("TRAP_INDEX_OOB"))] {
        for cc in compilers() {
            let src = |checked| source(body, "6usize", 6, len, "3usize", "2usize", checked);
            let (got, _) = run(&src(false), cc, &[], "two-output");
            let (want, _) = run(&src(true), cc, &[], "checked-two-output");
            assert_eq!(got["trap"]["code"].as_str(), trap);
            assert_eq!(comparable(&got["trap"]), comparable(&want["trap"]));
            assert_eq!(got["state"], want["state"]);
            if trap.is_some() { assert_eq!(got["trap"]["what"], "s.y[p + off]"); }
        }
    }
}

#[test]
fn nested_while_headers_observe_resizes_and_first_short_row() {
    for (len, grow) in [(9, false), (7, false), (0, true)] {
        let extend = if grow { "fill(inout s.y, n, 1.0);" } else { "" };
        let src = source("s.y[start + j] = s.x[j] + s.x[j];", "3usize", 3, len, "0usize", "1usize", false)
            .replace("for j in 0usize..n", &format!(
                "let mut start = 0usize; while start < 9usize {{ {extend} for j in 0usize..n"))
            .replace("s.acc = acc;", "start += n; } s.acc = acc;");
        for cc in compilers() {
            let (got, _) = run(&src, cc, &[], "strided-rows");
            let expected = init(3, 0.5).into_iter().map(|x| x + x).cycle().take(if grow { 9 } else { len }).collect::<Vec<_>>();
            assert_eq!(f64s(&got["state"]["y"]), expected);
            if len == 7 {
                assert_eq!(got["trap"]["code"], "TRAP_INDEX_OOB");
                assert_eq!(got["trap"]["what"], "s.y[start + j]");
            } else { assert!(got["trap"].is_null(), "{got}"); }
        }
    }
}

#[test]
fn sum_proofs_keep_overflow_and_the_first_failing_store() {
    let update = "let p = off + j; let q = p + k; s.x[p] += a; s.y[q] = s.x[p];";
    for (body, off, want, site) in [
        (update, "1usize", "TRAP_INDEX_OOB", "s.y[q]"),
        (update, "18446744073709551615usize", "TRAP_INT_OVERFLOW", "p + k"),
        ("let unused = off + j; s.y[j] = a; s.y[j] += a;", "18446744073709551615usize", "TRAP_INT_OVERFLOW", "off + j"),
    ] {
        for r in same("addends", body, "5usize", 6, 6, off, "2usize", &[]) {
            assert_eq!(r["trap"]["code"], want);
            assert_eq!(r["trap"]["what"], site);
        }
    }
}
