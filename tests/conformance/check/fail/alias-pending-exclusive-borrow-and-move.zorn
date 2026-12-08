//! expect: E_ALIAS_CONFLICT @ 10:25

fn add(inout first: Arena<i64>, move second: Arena<i64>) -> usize {
    arena_alloc(inout first, 0);
    return arena_len(in second);
}

fn check() -> usize {
    let mut a: Arena<i64> = arena_new();
    return add(inout a, move a);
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
