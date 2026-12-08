//! expect: E_INDEX_OOB_CONST @ 4:14

fn read(a: [i64; 2]) -> i64 {
    return a[2];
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
