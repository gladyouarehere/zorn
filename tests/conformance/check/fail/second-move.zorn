//! expect: E_USE_AFTER_MOVE @ 6:17

fn take(move a: Arena<i64>) -> Arena<i64> {
    let b = move a;
    assert arena_len(in b) == 0;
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
