//! expect: ok

fn rewrite(inout a: Arena<i64>) -> void {
    for h in handles(in a) {
        let n = a[h];
        arena_free(inout a, h);
        arena_alloc(inout a, n);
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
