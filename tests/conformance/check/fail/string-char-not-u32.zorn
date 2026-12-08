//! expect: E_TYPE_MISMATCH @ 18:36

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
    let c: i64 = 65;
    string_push_char(inout s.text, c);
}
