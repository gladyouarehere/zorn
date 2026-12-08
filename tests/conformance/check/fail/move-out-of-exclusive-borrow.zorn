//! expect: E_PARTIAL_MOVE @ 4:12

fn take(inout a: Arena<i64>) -> Arena<i64> {
    return move a;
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
