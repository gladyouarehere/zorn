//! expect: E_CAP_MISSING @ 17:5

struct State {
    text: String,
}

cell c {
    state: State;
    caps: [];
}

fn c.init() -> State {
    return State { text: string_from("hi") };
}

fn c.step(inout s: State, dt: f64) -> void {
    println(in s.text);
}
