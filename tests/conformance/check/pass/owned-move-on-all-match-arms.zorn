//! expect: ok

fn count(move a: Arena<i64>) -> usize {
    return arena_len(in a);
}

fn check(o: Option<usize>, move a: Arena<i64>) -> usize {
    let mut total = 0usize;
    match o {
        Some(n) => { total = count(move a) + n; },
        None => { total = count(move a); },
    }
    return total;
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
