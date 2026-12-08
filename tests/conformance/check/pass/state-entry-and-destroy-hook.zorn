//! expect: ok

fn c.read(in s: State) -> i64 {
    return s.n;
}

fn c.destroy(inout s: State) -> void {
    s.n = 0;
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
