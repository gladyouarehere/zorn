//! expect: E_MUTATE_IN @ 15:21

fn bump(inout x: i64) -> bool {
    x += 1;
    return true;
}

struct State {
    n: i64,
}

cell c {
    state: State;
    caps: [];
    invariant: bump(inout state.n);
}

fn c.init() -> State {
    return State { n: 0 };
}

fn c.step(inout s: State, dt: f64) -> void {
    s.n = cast<i64>(dt);
}
