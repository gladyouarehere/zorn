//! expect: ok

fn consume_len(n: usize, move a: Arena<i64>) -> usize {
    return n + arena_len(in a);
}

fn check(move a: Arena<i64>) -> usize {
    return consume_len(arena_len(in a), move a);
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
