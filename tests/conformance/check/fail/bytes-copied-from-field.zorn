//! expect: E_NOT_COPY @ 17:13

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
    let x = s.data;
}
