//! expect: E_MOVE_REQUIRED @ 4:13

fn count(move a: Arena<i64>) -> usize {
    let b = a;
    return arena_len(in b);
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
