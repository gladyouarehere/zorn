//! expect: E_ALIAS_CONFLICT @ 8:26

fn consume_first(move after: Arena<i64>, in before: Arena<i64>) -> usize {
    return arena_len(in before) + arena_len(in after);
}

fn check(move a: Arena<i64>) -> usize {
    return consume_first(move a, in a);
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
