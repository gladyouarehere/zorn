//! expect: E_TYPE_MISMATCH @ 4:12

fn less(a: Handle<State>, b: Handle<State>) -> bool {
    return a < b;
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
