//! ticks: 1
//! expect-trap: TRAP_CAST_RANGE in counter.step
//! expect-status: parked
//! expect-state: {"text":{"chars":2,"text":"a􏿿"}}

// U+10FFFF is the last scalar value; a surrogate is not one, and the failed push leaves the
// text unchanged (§10.6.18).
struct State {
    text: String,
}

cell counter {
    state: State;
    caps: [];
}

fn counter.init() -> State {
    return State { text: string_from("a") };
}

fn counter.step(inout s: State, dt: f64) -> void {
    string_push_char(inout s.text, 0x10FFFF);
    string_push_char(inout s.text, 0xD800);
}
