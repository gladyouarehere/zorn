//! expect: E_USE_AFTER_MOVE @ 19:26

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
    let b = bytes_new();
    s.data = move b;
    let n = bytes_len(in b);
}
