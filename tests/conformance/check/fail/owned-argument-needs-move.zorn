//! expect: E_MOVE_REQUIRED @ 8:20

fn consume(move a: Arena<i64>) -> usize {
    return arena_len(in a);
}

fn count(move a: Arena<i64>) -> usize {
    return consume(a);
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
