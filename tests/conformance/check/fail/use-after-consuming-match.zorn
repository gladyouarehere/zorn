//! expect: E_USE_AFTER_MOVE @ 17:20

enum Owned { Empty, Values(Arena<i64>) }

fn size(in o: Owned) -> usize {
    match o {
        Owned::Values(_) => { return 1; },
        Owned::Empty => { return 0; },
    }
}

fn twice(move o: Owned) -> usize {
    match move o {
        Owned::Values(_) => {},
        Owned::Empty => {},
    }
    return size(in o);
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
