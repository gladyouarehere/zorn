//! expect: E_TYPE_ANNOTATION_NEEDED @ 4:13

fn check() -> usize {
    let a = arena_new();
    return arena_len(in a);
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
