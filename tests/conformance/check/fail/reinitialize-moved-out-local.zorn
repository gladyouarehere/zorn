//! expect: E_USE_AFTER_MOVE @ 6:5

fn check() -> usize {
    let mut a: Arena<i64> = arena_new();
    let old = move a;
    a = arena_new();
    return arena_len(in old) + arena_len(in a);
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
