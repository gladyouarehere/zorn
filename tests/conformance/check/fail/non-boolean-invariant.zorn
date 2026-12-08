//! expect: E_TYPE_MISMATCH @ 10:16

struct State {
    n: i64,
}

cell c {
    state: State;
    caps: [];
    invariant: state.n;
}

fn c.init() -> State {
    return State { n: 0 };
}

fn c.step(inout s: State, dt: f64) -> void {
    s.n = cast<i64>(dt);
}
