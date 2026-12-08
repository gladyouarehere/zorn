//! expect: E_NOT_COPY @ 4:13

fn make() -> [Arena<i64>; 1] {
    return [arena_new(); 1];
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
