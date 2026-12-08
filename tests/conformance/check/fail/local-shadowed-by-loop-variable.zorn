//! expect: E_SHADOW @ 5:9

fn check() -> void {
    let n = 2;
    for n in 0..n {
        assert n >= 0;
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
