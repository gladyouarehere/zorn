//! expect: E_TYPE_MISMATCH @ 18:26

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
    let a: [u8; 2] = [0, 1];
    let n = bytes_len(in a);
}
