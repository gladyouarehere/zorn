//! expect: E_USE_AFTER_MOVE @ 5:43

fn length(move a: Arena<i64>) -> usize {
    let b = move a;
    return arena_len(in b) + arena_len(in a);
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
