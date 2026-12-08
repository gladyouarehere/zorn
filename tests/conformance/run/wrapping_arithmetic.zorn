//! ticks: 1
//! expect-state: {"signed":[-128,127,-2],"unsigned":[0,65535,1]}

struct State {
    signed: [i8; 3],
    unsigned: [u16; 3],
}

cell counter {
    state: State;
    caps: [];
}

fn counter.init() -> State {
    return State { signed: [127, -128, 127], unsigned: [65535, 0, 65535] };
}

fn counter.step(inout s: State, dt: f64) -> void {
    s.signed[0] = wrapping_add(s.signed[0], 1);
    s.signed[1] = wrapping_sub(s.signed[1], 1);
    s.signed[2] = wrapping_mul(s.signed[2], 2);
    s.unsigned[0] = wrapping_add(s.unsigned[0], 1);
    s.unsigned[1] = wrapping_sub(s.unsigned[1], 1);
    s.unsigned[2] = wrapping_mul(s.unsigned[2], 65535);
}
