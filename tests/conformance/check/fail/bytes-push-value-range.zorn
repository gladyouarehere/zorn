//! expect: E_LITERAL_RANGE @ 17:30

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
    bytes_push(inout s.data, 256);
}
