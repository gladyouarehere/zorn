//! expect: ok

fn identity(flag: bool, move a: Arena<i64>) -> Arena<i64> {
    if flag {
        return move a;
    }
    assert arena_len(in a) == 0;
    return move a;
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
