//! ticks: 1
//! expect-state: {"signed_right":-2,"unsigned_right":62,"signed_left":-128,"unsigned_left":128}

struct State {
    signed_right: i8,
    unsigned_right: u8,
    signed_left: i8,
    unsigned_left: u8,
}

cell counter {
    state: State;
    caps: [];
}

fn counter.init() -> State {
    return State { signed_right: -8, unsigned_right: 248, signed_left: 3, unsigned_left: 129 };
}

fn counter.step(inout s: State, dt: f64) -> void {
    s.signed_right >>= 2;
    s.unsigned_right >>= 2;
    s.signed_left <<= 7;
    s.unsigned_left <<= 7;
}
