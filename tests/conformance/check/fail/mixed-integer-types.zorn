//! expect: E_TYPE_MISMATCH @ 4:16

fn add(x: u8, y: i8) -> u8 {
    return x + y;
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
