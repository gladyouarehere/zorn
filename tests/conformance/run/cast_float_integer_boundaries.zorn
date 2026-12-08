//! ticks: 1
//! expect-state: {"signed_min": -9223372036854775808, "signed_high": 9223372036854774784, "unsigned_high": 18446744073709549568, "narrow": [0, 254, 255], "fractional": -12}

struct State {
    signed_min: i64,
    signed_high: i64,
    unsigned_high: u64,
    narrow: [u8; 3],
    fractional: i16,
}

cell counter {
    state: State;
    caps: [];
}

fn counter.init() -> State {
    return State { signed_min: 0, signed_high: 0, unsigned_high: 0, narrow: [1; 3], fractional: 0 };
}

fn counter.step(inout s: State, dt: f64) -> void {
    s.signed_min = cast<i64>(-9223372036854775808.0);
    s.signed_high = cast<i64>(9223372036854774784.0);
    s.unsigned_high = cast<u64>(18446744073709549568.0);
    s.narrow[0] = cast<u8>(0.0f32);
    s.narrow[1] = cast<u8>(254.875f32);
    s.narrow[2] = cast<u8>(255.0f32);
    s.fractional = cast<i16>(-12.875f32);
}
