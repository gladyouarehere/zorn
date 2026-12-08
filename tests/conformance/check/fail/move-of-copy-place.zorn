//! expect: E_TYPE_MISMATCH @ 5:12

fn check() -> i64 {
    let x = 1;
    return move x;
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
