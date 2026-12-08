//! expect: E_TYPE_MISMATCH @ 18:27

struct State {
    text: String,
}

cell c {
    state: State;
    caps: [];
}

fn c.init() -> State {
    return State { text: string_new() };
}

fn c.step(inout s: State, dt: f64) -> void {
    let b = bytes_new();
    let n = string_len(in b);
}
