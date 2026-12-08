//! expect: E_TYPE_MISMATCH @ 4:12

fn same(a: [u8; 1], b: [u8; 1]) -> bool {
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
