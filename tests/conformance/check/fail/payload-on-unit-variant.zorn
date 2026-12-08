//! expect: E_VARIANT_PAYLOAD @ 6:12

enum ParseResult { Ok(i64), Empty }

fn make() -> ParseResult {
    return ParseResult::Empty(1);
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
