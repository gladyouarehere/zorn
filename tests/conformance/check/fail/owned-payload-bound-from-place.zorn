//! expect: E_PARTIAL_MOVE @ 7:23

enum Owned { Empty, Values(Arena<i64>) }

fn size(in o: Owned) -> usize {
    match o {
        Owned::Values(values) => { return arena_len(in values); },
        Owned::Empty => { return 0; },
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
