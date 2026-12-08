//! expect: E_MATCH_DUPLICATE_ARM @ 6:9

fn check(x: Option<i64>) -> void {
    match x {
        Some(n) => { assert n == 0; },
        Some(m) => { assert m == 0; },
        None => {},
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
