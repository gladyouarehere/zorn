//! expect: E_SHADOW @ 4:9

fn check(n: i64) -> i64 {
    let n = n + 1;
    return n;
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
