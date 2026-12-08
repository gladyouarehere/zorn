//! expect: ok

fn add(x: Option<i64>, y: Option<i64>) -> i64 {
    let mut total = 0;
    match x {
        Some(n) => { total += n; },
        None => {},
    }
    match y {
        Some(n) => { total += n; },
        None => {},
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
