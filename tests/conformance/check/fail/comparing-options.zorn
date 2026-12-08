//! expect: E_TYPE_MISMATCH @ 4:12

fn same(x: Option<i64>, y: Option<i64>) -> bool {
    return x == y;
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
