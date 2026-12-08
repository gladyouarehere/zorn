//! expect: E_TYPE_MISMATCH @ 6:12

enum ParseResult { Ok(i64), Err(usize) }

fn same(a: ParseResult, b: ParseResult) -> bool {
    return a == b;
}

struct State {
    n: i64,
}

cell c {
    state: State;
    caps: [];
}

fn c.init() -> State {
    return State { n: 0 };
}

fn c.step(inout s: State, dt: f64) -> void {
    s.n = cast<i64>(dt);
}
