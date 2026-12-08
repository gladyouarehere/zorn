//! expect: E_MATCH_NOT_EXHAUSTIVE @ 6:5

enum ParseResult { Ok(i64), Err(usize), Empty }

fn value(r: ParseResult) -> i64 {
    match r {
        ParseResult::Ok(n) => { return n; },
        ParseResult::Empty => { return 0; },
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
