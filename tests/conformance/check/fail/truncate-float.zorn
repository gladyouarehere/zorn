//! expect: E_CAST_INVALID @ 4:12

fn low_bits(x: f64) -> u8 {
    return truncate<u8>(x);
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
