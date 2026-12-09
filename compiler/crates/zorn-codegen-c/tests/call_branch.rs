//! Recursive return guards retain entry polls, effects and trap sites.
mod common;
use common::*;

const SOURCE: &str = "
struct S { tree: u64, zero: u64, one: u64, depth: u64, visits: u64, count: u64, ticks: u64 }
cell c { state: S; caps: []; }
fn fib(n: u64) -> u64 {
    if n < 2 { return n; }
    return fib(n - 1) + fib(n - 2);
}
fn depth(n: u64) -> u64 {
    if n == 0 { return 0; }
    return depth(n - 1) + 1;
}
fn count(inout s: S, n: u64) -> u64 {
    s.visits += 1;
    if n == 0 { return s.visits; }
    return count(inout s, n - 1);
}
fn overflow(n: u64) -> u64 {
    if n == 1 { return n + 18446744073709551615u64; }
    return overflow(n - 1);
}
fn c.init() -> S {
    return S { tree: 0, zero: 0, one: 0, depth: 0, visits: 0, count: 0, ticks: 0 };
}
fn c.step(inout s: S, dt: f64) -> void {
    if s.ticks == 1 { s.tree = overflow(2); }
    s.tree = fib(13);
    s.zero = fib(0);
    s.one = fib(1);
    s.depth = depth(73);
    s.count = count(inout s, 5);
    s.ticks += 1;
}
";

#[test]
fn return_guards_preserve_recursion_effects_traps_and_polls() {
    let ir = program(SOURCE);
    let ccs = compilers();
    assert!(!ccs.is_empty());
    for cc in ccs {
        let dir = TempDir::new("call-branch");
        let built = build(&ir, dir.path(), cc, "-O2", &[])
            .unwrap_or_else(|e| panic!("{cc}: {e}: {}", e.details));
        let run = run_cell(&built.binary, false, &["--ticks".into(), "1".into()]);
        assert_eq!(run.json["status"], "running", "{cc}: {} {}", run.json, run.stderr);
        assert_eq!(run.json["state"]["tree"], 233);
        assert_eq!(run.json["state"]["zero"], 0);
        assert_eq!(run.json["state"]["one"], 1);
        assert_eq!(run.json["state"]["depth"], 73);
        assert_eq!(run.json["state"]["count"], 6);
        assert_eq!(run.json["state"]["visits"], 6);
        let trap = run_cell(&built.binary, false, &["--ticks".into(), "2".into()]);
        assert_eq!(trap.json["status"], "parked", "{cc}: {}", trap.json);
        assert_eq!(trap.json["trap"]["code"], "TRAP_INT_OVERFLOW");
        assert_eq!(trap.json["trap"]["fn"], "overflow");
        let poll = run_cell(&built.binary, false, &["--ticks".into(), "1".into(),
            "--deadline-safepoints".into(), "8".into()]);
        assert_eq!(poll.json["status"], "parked", "{cc}: {}", poll.json);
        assert_eq!(poll.json["trap"]["code"], "TRAP_DEADLINE");
        assert_eq!(poll.json["trap"]["fn"], "fib");
    }
}

#[test]
fn recursive_stack_overflow_keeps_its_site() {
    let source = std::fs::read_to_string(repo().join("tests/conformance/run/recursion_stack_overflow.zorn")).unwrap();
    let ir = program(&source);
    for cc in compilers() {
        let dir = TempDir::new("recursive-stack-site");
        let built = build(&ir, dir.path(), cc, "-O2", &[])
            .unwrap_or_else(|e| panic!("{cc}: {e}: {}", e.details));
        let run = run_cell(&built.binary, false, &["--ticks".into(), "1".into()]);
        assert_eq!(run.json["status"], "parked", "{cc}: {}", run.json);
        assert_eq!(run.json["trap"]["code"], "TRAP_STACK_OVERFLOW");
        assert_eq!(run.json["trap"]["fn"], "descend");
    }
}
