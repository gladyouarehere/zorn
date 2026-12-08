//! expect: E_TYPE_MISMATCH @ 18:34

struct State {
    data: Bytes,
}

cell c {
    state: State;
    caps: [];
}

fn c.init() -> State {
    return State { data: bytes_new() };
}

fn c.step(inout s: State, dt: f64) -> void {
    let i: u32 = 0;
    let b = bytes_get(in s.data, i);
}
