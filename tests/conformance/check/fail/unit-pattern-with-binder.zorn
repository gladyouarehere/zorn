//! expect: E_VARIANT_PAYLOAD @ 8:9

enum ParseResult { Ok(i64), Empty }

fn value(r: ParseResult) -> i64 {
    match r {
        ParseResult::Ok(n) => { return n; },
        ParseResult::Empty(x) => { return 0; },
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
