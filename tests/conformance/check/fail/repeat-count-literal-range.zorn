//! expect: E_LITERAL_RANGE @ 4:19

fn bytes() -> u8 {
    let b = [0u8; 256u8];
    return b[0];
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
