//! expect: ok

fn check(inout first: Arena<i64>, in second: Arena<i64>) -> bool {
    let h = arena_alloc(inout first, 3);
    return arena_contains(in second, h);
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
