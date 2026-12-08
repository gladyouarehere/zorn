//! expect: E_MOVE_IN_LOOP @ 7:21

fn check() -> void {
    for i in 0..1 {
        let a: Arena<i64> = arena_new();
        for j in i..1 {
            let b = move a;
            assert arena_len(in b) == cast<usize>(j);
        }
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
