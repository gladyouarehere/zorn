//! expect: E_TYPE_MISMATCH @ 4:18

fn check(lo: u32, hi: u64) -> void {
    for i in lo..hi {
        assert i >= lo;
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
