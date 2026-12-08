//! ticks: 1
//! expect-trap: TRAP_INDEX_OOB in counter.step
//! expect-status: parked
//! expect-state: {"text":{"chars":2,"text":"éa"},"part":{"chars":1,"text":"é"}}

// A slice must start and end at code point boundaries (§10.6.18): byte 1 lies inside "é".
struct State {
    text: String,
    part: String,
}

cell counter {
    state: State;
    caps: [];
}

fn counter.init() -> State {
    return State { text: string_from("éa"), part: string_new() };
}

fn counter.step(inout s: State, dt: f64) -> void {
    s.part = string_slice(in s.text, 0, 2);
    s.part = string_slice(in s.text, 1, 3);
}
