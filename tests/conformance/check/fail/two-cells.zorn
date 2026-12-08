//! expect: E_CELL_COUNT @ 20:1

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

cell extra {
    state: State;
    caps: [];
}

fn extra.init() -> State {
    return State { n: 0 };
}

fn extra.step(inout s: State, dt: f64) -> void {
    s.n = cast<i64>(dt);
}
