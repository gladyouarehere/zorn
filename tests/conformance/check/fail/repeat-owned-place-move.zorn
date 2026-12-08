//! expect: E_NOT_COPY @ 4:13

fn make(move a: Arena<i64>) -> [Arena<i64>; 2] {
    return [move a; 2];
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
