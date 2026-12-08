//! ticks: 1
//! expect-trap: TRAP_INDEX_OOB in counter.step
//! expect-status: parked
//! expect-state: {"c":233}

// string_char_at needs the first byte of a code point; byte 2 continues "é" (§10.6.18).
struct State {
    c: u32,
}

cell counter {
    state: State;
    caps: [];
}

fn counter.init() -> State {
    return State { c: 0 };
}

fn counter.step(inout s: State, dt: f64) -> void {
    let t = string_from("aé");
    s.c = string_char_at(in t, 1);
    s.c = string_char_at(in t, 2);
}
