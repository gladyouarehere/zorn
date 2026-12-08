//! expect: E_TYPE_MISMATCH @ 18:35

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
    s.text = string_new();
    string_push_str(inout s.text, true);
}
