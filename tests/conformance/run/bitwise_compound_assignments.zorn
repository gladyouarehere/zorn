//! ticks: 1
//! expect-state: {"value":170}

struct State {
    value: u8,
}

cell counter {
    state: State;
    caps: [];
}

fn counter.init() -> State {
    return State { value: 0b11110000 };
}

fn counter.step(inout s: State, dt: f64) -> void {
    s.value &= 0xCC;
    s.value |= 0x01;
    s.value ^= 0x94;
    s.value = ~s.value;
}
