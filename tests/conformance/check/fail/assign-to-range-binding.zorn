//! expect: E_MUTATE_IN @ 5:9

fn check() -> void {
    for i in 0..1 {
        i += 1;
    }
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
