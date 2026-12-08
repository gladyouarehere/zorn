//! expect: E_USE_AFTER_MOVE @ 19:27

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
    let t = string_from("a");
    s.text = move t;
    let n = string_len(in t);
}
