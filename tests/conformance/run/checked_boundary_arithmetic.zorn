//! ticks: 1
//! expect-state: {"signed_min": -2147483648, "signed_max": 9223372036854775807, "unsigned_max": 65535, "negated": 127}

struct State {
    signed_min: i32,
    signed_max: i64,
    unsigned_max: u16,
    negated: i8,
}

cell counter {
    state: State;
    caps: [];
}

fn counter.init() -> State {
    return State { signed_min: -2147483647, signed_max: 9223372036854775806, unsigned_max: 257, negated: -127 };
}

fn counter.step(inout s: State, dt: f64) -> void {
    s.signed_min -= 1;
    s.signed_max += 1;
    s.unsigned_max *= 255;
    s.negated = -s.negated;
}
