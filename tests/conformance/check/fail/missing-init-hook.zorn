//! expect: E_HOOK_SIG @ 7:6

struct State {
    n: i64,
}

cell c {
    state: State;
    caps: [];
}

fn c.step(inout s: State, dt: f64) -> void {
    s.n = cast<i64>(dt);
}
