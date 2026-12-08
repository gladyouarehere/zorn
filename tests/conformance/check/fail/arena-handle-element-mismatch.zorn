//! expect: E_TYPE_MISMATCH @ 4:14

fn read(in a: Arena<u64>, h: Handle<i64>) -> u64 {
    return a[h];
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
