//! expect: E_MOVE_REQUIRED @ 4:12

fn identity(move a: Arena<i64>) -> Arena<i64> {
    return a;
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
