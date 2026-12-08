//! expect: ok

struct Owner {
    data: Arena<i64>,
}

fn make(move a: Arena<i64>) -> Owner {
    return Owner { data: move a };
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
