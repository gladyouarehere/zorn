//! expect: E_PARTIAL_MOVE @ 8:12

struct Owner {
    data: Arena<i64>,
}

fn take(move o: Owner) -> Arena<i64> {
    return move o.data;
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
