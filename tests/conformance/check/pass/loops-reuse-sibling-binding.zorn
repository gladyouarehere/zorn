//! expect: ok

fn check() -> void {
    for i in 0..2 {
        if i == 0 {
            continue;
        }
        break;
    }
    for i in 0..2 {
        assert i >= 0;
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
