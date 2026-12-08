//! expect: E_FRAME_TOO_LARGE @ 3:4

fn first(data: [u8; 65537]) -> u8 {
    return data[0];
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
