//! expect: ok

fn count(move a: Arena<i64>) -> usize {
    return arena_len(in a);
}

fn check(flag: bool, move a: Arena<i64>) -> usize {
    let mut n = 0usize;
    if flag {
        n = count(move a);
    } else {
        n = count(move a) + 1;
    }
    return n;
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
