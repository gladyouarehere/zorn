//! expect: ok

fn value(o: Option<i64>) -> i64 {
    match o {
        Some(n) => { return n; },
        _ => { return 0; },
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
