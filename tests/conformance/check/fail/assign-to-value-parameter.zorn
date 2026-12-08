//! expect: E_MUTATE_IN @ 4:5

fn read(x: i64) -> i64 {
    x = 2;
    return x;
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
