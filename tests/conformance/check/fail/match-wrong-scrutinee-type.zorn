//! expect: E_TYPE_MISMATCH @ 4:11

fn check(n: i64) -> void {
    match n {
        _ => {},
    }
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
