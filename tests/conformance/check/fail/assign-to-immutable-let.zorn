//! expect: E_MUTATE_IN @ 5:5

fn read() -> i64 {
    let x = 1;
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
