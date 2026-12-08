//! expect: E_DIV_ZERO_CONST @ 4:16

fn quotient(x: i64) -> i64 {
    return x / 0;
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
