//! expect: E_MUTATE_IN @ 8:11

fn clear(inout x: i64) -> void {
    x = 0;
}

fn check() -> void {
    clear(inout (1 + 2));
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
