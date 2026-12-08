//! expect: ok

fn check(flag: bool) -> usize {
    let a: Arena<i64> = arena_new();
    if flag {
        let b: Arena<i64> = arena_new();
        return arena_len(in b);
    } else {
        let b: Arena<i64> = arena_new();
        assert arena_len(in b) == 0;
    }
    return arena_len(in a);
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
