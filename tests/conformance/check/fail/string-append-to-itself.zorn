//! expect: E_ALIAS_CONFLICT @ 17:33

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
    string_append(inout s.text, in s.text);
}
