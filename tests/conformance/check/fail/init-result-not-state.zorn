//! expect: E_HOOK_SIG @ 12:4

struct State {
    n: i64,
}

cell c {
    state: State;
    caps: [];
}

fn c.init() -> i64 {
    return 0;
}

fn c.step(inout s: State, dt: f64) -> void {
    s.n = cast<i64>(dt);
}
