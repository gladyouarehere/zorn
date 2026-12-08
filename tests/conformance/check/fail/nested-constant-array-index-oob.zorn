//! expect: E_INDEX_OOB_CONST @ 4:17

fn read(a: [[u8; 1]; 2]) -> u8 {
    return a[1][1];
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
