//! expect: E_TYPE_MISMATCH @ 4:14

fn first(a: [i64; 1], i: u64) -> i64 {
    return a[i];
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
