//! expect: ok

fn check(move a: Arena<i64>) -> Handle<i64> {
    return arena_alloc(inout a, 1);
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
