//! expect: E_CONDITIONAL_MOVE @ 4:5

fn check(flag: bool, move a: Arena<i64>) -> void {
    if flag {
        let b = move a;
        assert arena_len(in b) == 0;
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
