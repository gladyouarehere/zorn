//! expect: ok

fn count(move a: Arena<i64>) -> usize {
    return arena_len(in a);
}

fn check() -> void {
    for i in 0usize..2 {
        let a: Arena<i64> = arena_new();
        assert count(move a) <= i;
    }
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
