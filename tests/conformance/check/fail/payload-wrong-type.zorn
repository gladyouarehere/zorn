//! expect: E_TYPE_MISMATCH @ 6:28

enum ParseResult { Ok(i64), Err(usize) }

fn make() -> ParseResult {
    return ParseResult::Ok(true);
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
