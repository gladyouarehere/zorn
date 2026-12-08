//! expect: E_TYPE_MISMATCH @ 4:17

fn shift(x: u64, n: u64) -> u64 {
    return x << n;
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
