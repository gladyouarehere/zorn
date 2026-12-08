//! expect: E_ARG_COUNT @ 8:12

fn increment(x: i64) -> i64 {
    return x + 1;
}

fn check() -> i64 {
    return increment();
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
