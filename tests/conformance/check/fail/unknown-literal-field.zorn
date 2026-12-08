//! expect: E_UNKNOWN_FIELD @ 4:26

fn make() -> State {
    return State { n: 0, foreign: 1 };
}

struct State {
    n: i64,
}

cell c {
    state: State;
    caps: [];
}

fn c.init() -> State {
    return State { n: 0 };
}

fn c.step(inout s: State, dt: f64) -> void {
    s.n = cast<i64>(dt);
}
